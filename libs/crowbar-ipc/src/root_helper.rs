// SPDX-License-Identifier: MIT
//! Shared wire contract between CrowbarOS clients (`crowbar-actions`, `crowbar`,
//! default apps, and Lever) and Base's root helper service (`crowbar-root-helper`).
//!
//! Framing is [`crate::frames`]: 4-byte big-endian length-prefixed UTF-8 JSON
//! starting with the exact version-1 handshake `{"version":1}` in both
//! directions. Framed JSON carries single-reply read-only queries, streaming
//! command output ([`RootReply::Output`]), and Fulcrum ask frames
//! ([`FulcrumAskRequest`] / [`FulcrumAskReply`], and Fulcrum's unprompted
//! [`FulcrumEvent`]) over the root helper's sockets. The ask channel to
//! Fulcrum states [`FULCRUM_ASK_VERSION`] in place of version 1, and an ask
//! carries its act as an [`AskAct`]: the words the ask shows.
//! Callers should keep the socket open (do not half-close the write side) while
//! waiting on an ask; the root helper treats peer hangup as caller disconnect
//! and cancels the ask.
//!
//! Off the desktop, the person's own act takes their password instead: the root helper sends
//! [`RootReply::Password`], and the caller
//! answers with one password frame ([`password_frame`]), which carries the
//! password as hex so that no JSON escaping, and no parser's scratch copy,
//! ever holds it.
//!
//! Each typed OS action has one definition here that both ends use: its name
//! ([`RootAction`]), the request for it (the constructors of [`RootAct`]),
//! the keys of its arguments, and the type of its answer. A no at Fulcrum's
//! ask has one too: [`AskRefusal`] is what the root helper writes, and
//! [`ask_refusal`] is how a caller reads it.
//!
//! A caller's end of the socket has one definition too: [`Exchange`] makes
//! the handshake, sends one request, and reads the replies one at a time.
//! What a caller does with each reply, and how long it waits, is its own.

mod act_words;
mod actions;
mod ask;
mod exchange;
mod system_copy;
mod system_files;
mod unseen;
mod update;

pub use act_words::{ActRow, ActWords, AskAct, BatchWords, batch_title};
pub use actions::{
    APPLIED_ANSWER_LOST, ARG_CHANGES, ARG_DELEGATED_COPY, ARG_LABEL, ARG_NAME, ARG_PACKAGES, ARG_RECORD, ARG_SYNC,
    ARG_ZONE, CoreCopy, PowerAct, PowerActResult, RootAction, ServiceAct, ServiceActResult, Snapshot, SnapshotChange,
    SnapshotInventory, SoftwareResult, SoftwareUpdateResult, TimeZoneChange, UPDATE_THE_SYSTEM_FIRST, batch_failure,
    if_no_update_waits, refusal_of_an_install, waits_for_an_update, without_its_batch,
};
pub use ask::{AskRefusal, ask_refusal};
pub use exchange::{BeginError, Exchange};
pub use system_copy::{
    AppliedChanges, AppliedFile, AppliedFileRule, AppliedFileState, AppliedRecord, AppliedRecords, AppliedState,
    MAX_APPLIED_BYTES, MAX_APPLIED_FILES, MAX_APPLIED_PATH, MAX_APPLIED_TEXT, SystemCopyEdit, SystemCopyFile,
    applied_attributes, applied_mode, applied_owner, applied_path, applied_text, is_valid_applied_record,
    is_valid_system_copy,
};
pub use system_files::{
    GroupProgram, ListedPackage, ListedRelease, MAX_ACTS_BESIDE_SYSTEM_FILES, MAX_GROUP_PROGRAMS, MAX_SYSTEM_FILES,
    SYSTEM_FILES_DIR, SYSTEM_FILES_ROOT, SystemFile, SystemFileMode, SystemFilesChange, SystemFilesGroupKept,
    SystemFilesInPlace, SystemFilesInstalled, SystemFilesOf, SystemFilesRequest, SystemFilesRule, list_text,
};
pub use unseen::{misleads, unseen};
pub use update::{
    AppPackages, AppPackagesPart, CleanUpRequest, CleanedUp, MAX_KEPT_PACKAGES, MAX_UPDATE_APPS, RESTORE_WAITS,
    RestartReason, UPDATE_LABEL_REFUSED, UPDATE_SNAPSHOTS_KEPT, UpdateAnswer, UpdatePart, UpdateRequest, UpdateStep,
    UpdateStepState, UpdateTurn, is_update_snapshot_label, is_valid_app_name, update_snapshot_label,
    update_snapshot_time,
};

use crate::frames;
use crate::secret::Secret;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::PathBuf;

/// Default Unix socket path where Base's root helper listens.
pub const DEFAULT_SOCKET_PATH: &str = "/run/crowbar-root-helper/socket";

/// Optional environment variable overriding [`DEFAULT_SOCKET_PATH`] (for tests).
pub const ENV_SOCKET_PATH: &str = "CROWBAR_ROOT_HELPER_SOCKET";

/// Environment variable naming the thread a call is made for. Lever sets it
/// to the thread's ID on each thread's `crowbar` call and harness process, and
/// a caller that finds it non-empty sends its value as the `thread_id` of its
/// [`RootRequest`], so the root helper attributes the act to that thread.
pub const ENV_THREAD_ID: &str = "CROWBAR_THREAD_ID";

/// Where Base's snapshot helper mounts the whole of the person's storage, a
/// second view of the device the system is on, to reach the snapshot store.
/// A reader of the mounted volumes leaves it out.
pub const STORAGE_TOP: &str = "/run/crowbar-storage/top";

/// Default Unix socket path where Fulcrum listens for root helper asks.
pub const DEFAULT_FULCRUM_ASK_SOCKET: &str = "/run/crowbar-trusted/root-helper/compositor";

/// Wire protocol version spoken on the root helper's socket.
pub const PROTOCOL_VERSION: u32 = frames::VERSION_1;

/// Wire protocol version spoken on Fulcrum's ask socket, where an act is an
/// [`AskAct`].
pub const FULCRUM_ASK_VERSION: u32 = 2;

/// Maximum request frame accepted by the root helper (256 KiB).
pub const MAX_REQUEST_FRAME: usize = 256 * 1024;

/// Maximum reply frame accepted by clients (4 MiB).
pub const MAX_REPLY_FRAME: usize = frames::DEFAULT_MAX_FRAME;

/// Most packages one `software install` or `software remove` act names.
pub const MAX_PACKAGES_PER_ACT: usize = 64;

/// Most acts in one batch, which the person answers with one yes.
pub const MAX_BATCH_ACTS: usize = 32;

/// Most arguments in one explicit root command, the program included.
pub const MAX_COMMAND_ARGS: usize = 256;

/// Most bytes in one argument or working directory of an explicit root command.
pub const MAX_COMMAND_ARG_BYTES: usize = 4096;

/// Resolves the root helper socket path from [`ENV_SOCKET_PATH`] (when set and
/// non-empty) or [`DEFAULT_SOCKET_PATH`].
pub fn resolve_socket_path() -> PathBuf {
    if let Some(path) = std::env::var_os(ENV_SOCKET_PATH)
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    PathBuf::from(DEFAULT_SOCKET_PATH)
}

/// Validates a Void XBPS package name or `<name>-<version>` operand so option
/// injection (`--repository`, `-y`, paths, whitespace) is impossible.
pub fn is_valid_xbps_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

/// Most system snapshots Base keeps at once.
pub const MAX_SNAPSHOTS: usize = 128;

/// Validates a system snapshot label: 1 to 48 ASCII letters, digits, hyphens,
/// or underscores, starting with a letter or digit, so a label can never name
/// a path outside Base's snapshot store or read as an option.
pub fn is_valid_snapshot_label(label: &str) -> bool {
    (1..=48).contains(&label.len())
        && label.as_bytes()[0].is_ascii_alphanumeric()
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Where Base keeps core dumps, root's alone to read: each is
/// `core.<program>.<process>.<time>`, as Base's core dump handler names it.
pub const CORES_DIR: &str = "/var/log/crowbar-cores";

/// Where `diagnostics core` puts the person's copy of a core, under their
/// home.
pub const CORES_IN_HOME: &str = ".cache/crowbaros/cores";

/// The program a core dump came from, by its name, or `None` when `name` is
/// not one Base's core dump handler gives: `core.`, the program's name of 1
/// to 32 ASCII letters, digits, dots, hyphens, underscores, or `+`, then the
/// process ID and the time, each in digits. Such a name holds no `/`, so it
/// never leaves [`CORES_DIR`], and no half-written core ends in digits.
pub fn core_program(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("core.")?;
    let (rest, time) = rest.rsplit_once('.')?;
    let (program, pid) = rest.rsplit_once('.')?;
    let digits = |s: &str| (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let program_ok = (1..=32).contains(&program.len())
        && program
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b));
    (digits(pid) && digits(time) && program_ok).then_some(program)
}

/// Where Base's enabled runit services are, each a directory (or a link to
/// one) named for its service.
pub const SERVICE_DIR: &str = "/var/service";

/// Where the runit services a machine has are, on or off, each a directory
/// named for its service. One that is on has a link to it in [`SERVICE_DIR`].
pub const SERVICE_SOURCE_DIR: &str = "/etc/sv";

/// Validates a runit service name: 1 to 64 ASCII letters, digits, dots,
/// hyphens, underscores, or `@`, starting with any of them but a dot or a
/// hyphen, so a name can never be a path, leave [`SERVICE_DIR`], be one
/// runit passes over (a leading dot), or read as an option.
pub fn is_valid_service_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !matches!(name.as_bytes()[0], b'.' | b'-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-@".contains(&b))
}

/// The services Base keeps up: the desktop and what it stands on. The root
/// helper's `services stop`, `services restart` and `services disable` refuse
/// each, for the person or a thread, alone or in a batch; `services start` may
/// bring one that is down back. Each comes with what it is, which a refusal gives as its
/// reason. The guard is on those actions: an explicit root command is shown
/// at the ask as the command it is, as any is.
pub const KEPT_UP_SERVICES: &[(&str, &str)] = &[
    (
        "crowbar-compositor",
        "Fulcrum, which draws the desktop and holds every ask",
    ),
    (
        "crowbar-shell",
        "the shell: the bar, the lock screen, and the Agent's surface",
    ),
    (
        "crowbar-launcher",
        "the launcher service, which starts every app and keeps the person's session bus",
    ),
    (
        "crowbar-unlock",
        "the unlock authority, without which the desktop cannot be unlocked",
    ),
    ("crowbar-root-helper", "the root helper, which carries out this act"),
    ("crowbar-lever", "Lever, which every thread runs in"),
    (
        "crowbar-monitor-status",
        "the service report that Monitor and the services list action read",
    ),
    (
        "seatd",
        "the seat manager, through which Fulcrum holds the displays and input",
    ),
    (
        "dbus",
        "the system bus, which Wi-Fi, Bluetooth, and the desktop's services answer on",
    ),
    (
        "udevd",
        "the device manager, which brings up keyboards, pointers, and displays",
    ),
];

/// What a service Base keeps up is, or `None` when the service may be
/// stopped, restarted and turned off.
pub fn kept_up_service(name: &str) -> Option<&'static str> {
    KEPT_UP_SERVICES
        .iter()
        .find(|(kept, _)| *kept == name)
        .map(|(_, what)| *what)
}

/// The reason `act`, a [`ServiceAct`]'s word, on `name` is refused before any
/// ask, or `None` when it may go to the ask. A service Base keeps up may be
/// started, never stopped, restarted or turned off.
pub fn service_act_refusal(act: &str, name: &str) -> Option<String> {
    let what = kept_up_service(name)?;
    matches!(
        ServiceAct::named(act),
        Some(ServiceAct::Stop | ServiceAct::Restart | ServiceAct::Disable)
    )
    .then(|| {
        format!(
            "Base keeps '{name}' up: it is {what}. It may be started from here, never stopped, restarted or turned off."
        )
    })
}

fn default_empty_object() -> Value {
    Value::Object(Map::new())
}

/// Who asked the root helper to act, as attributed by control group (first) and
/// Lever's fallback thread tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CallerIdentity {
    /// The person's own program (desktop app, terminal, console, or SSH).
    Person,
    /// A Lever thread identified by its control group or Lever's tag.
    Thread { thread_id: String },
}

impl CallerIdentity {
    /// The thread that asked, or `None` for the person's own program.
    pub fn thread(&self) -> Option<&str> {
        match self {
            Self::Person => None,
            Self::Thread { thread_id } => Some(thread_id),
        }
    }

    /// Compact single-token label for audit logs (never contains whitespace).
    pub fn audit_label(&self) -> String {
        match self {
            Self::Person => "person".to_string(),
            Self::Thread { thread_id } => format!("thread:{thread_id}"),
        }
    }
}

/// One privileged act requested of the root helper.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RootAct {
    /// A typed CrowbarOS OS action (`<thing> <act>` with JSON object arguments).
    Action {
        thing: String,
        act: String,
        #[serde(default = "default_empty_object")]
        args: Value,
    },
    /// An explicit root command (`argv` and working directory, never a shell string).
    Command { argv: Vec<String>, cwd: String },
}

/// Client -> root helper request sent after the version-1 handshake.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum RootRequest {
    /// Read-only liveness and caller-attribution probe.
    Status {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
    /// Carry out one typed action or explicit command.
    Act {
        act: RootAct,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
    /// Carry out an ordered list of acts behind one ask.
    Batch {
        acts: Vec<RootAct>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
}

impl RootRequest {
    pub fn delegated_copy(&self) -> Option<&str> {
        let Self::Act {
            act: RootAct::Action { thing, act, args },
            ..
        } = self
        else {
            return None;
        };
        if thing != "system-copy" || act != "apply" {
            return None;
        }
        args.get(ARG_DELEGATED_COPY)?.as_str()
    }

    /// Optional thread tag carried by Lever or `crowbar` (`CROWBAR_THREAD_ID`).
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Status { thread_id } | Self::Act { thread_id, .. } | Self::Batch { thread_id, .. } => {
                thread_id.as_deref()
            }
        }
    }
}

/// Machine-readable error codes returned by the root helper, aligned with
/// `crowbar-actions`'s `ErrorKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RootErrorCode {
    NotApplied,
    InvalidInput,
    Conflict,
    Unavailable,
    PermissionDenied,
    CorruptState,
    IoError,
    Internal,
}

impl RootErrorCode {
    /// Stable kebab-case identifier matching JSON serialization and audit logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotApplied => "not-applied",
            Self::InvalidInput => "invalid-input",
            Self::Conflict => "conflict",
            Self::Unavailable => "unavailable",
            Self::PermissionDenied => "permission-denied",
            Self::CorruptState => "corrupt-state",
            Self::IoError => "io-error",
            Self::Internal => "internal",
        }
    }
}

/// Which standard stream a streamed command output chunk came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputStream {
    Stdout,
    Stderr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionCheck {
    pub current: bool,
}

/// Root helper -> client reply frame sent after the version-1 handshake.
///
/// Intermediate [`RootReply::Output`] frames stream live output directly from
/// the root helper to the caller before a terminal [`RootReply::Ok`],
/// [`RootReply::Error`], or [`RootReply::Status`] frame ends the exchange.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
pub enum RootReply {
    CheckSelection {
        record: String,
    },
    Status {
        version: u32,
        caller: CallerIdentity,
    },
    /// The person said yes, and the act begins now: sent once, before any
    /// output, so a caller knows the act is no longer waiting on the ask.
    Running,
    Output {
        stream: OutputStream,
        text: String,
    },
    /// Where an update is: sent for `software update-everything` alone, as
    /// each of its parts begins and ends.
    Step {
        step: UpdateStep,
        state: UpdateStepState,
        /// The app whose packages [`UpdateStep::App`] is about.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        /// The label of the snapshot that was made.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// Why the part failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// The caller puts the apps' own files in place now, and answers with one
    /// [`UpdateTurn`] so that the clean-up begins: sent once, for an update
    /// that asked for a clean-up and whose system part went well.
    YourTurn {
        /// Why the machine has to restart as things are now, for a caller that
        /// never hears how the update ended.
        restart: Vec<RestartReason>,
        /// The unused packages the ask showed. The caller answers which of
        /// them an app uses.
        packages: Vec<String>,
    },
    Ok {
        result: Value,
    },
    Error {
        code: RootErrorCode,
        message: String,
    },
    /// The person's own act, off the desktop or with Fulcrum away, takes the
    /// person's password at the caller's terminal before it runs.
    /// `act` is the exact act in the words an ask would show, as lines of
    /// text ([`AskAct::text`]), and `account` the person's account. `wrong`
    /// says the last password was wrong. The caller answers with one
    /// [`password_frame`], or hangs up to cancel.
    Password {
        act: String,
        account: String,
        wrong: bool,
    },
}

/// The longest password, in bytes, a caller sends: room for the 1024
/// characters the lock screen takes, at up to four bytes each.
pub const MAX_PASSWORD_BYTES: usize = 4096;

/// How many passwords one act takes before the root helper refuses it.
pub const PASSWORD_TRIES: u32 = 3;

const PASSWORD_FRAME_START: &[u8] = br#"{"op":"password","hex":""#;
const PASSWORD_FRAME_END: &[u8] = br#""}"#;

/// The longest password frame, in bytes.
pub const MAX_PASSWORD_FRAME: usize = PASSWORD_FRAME_START.len() + 2 * MAX_PASSWORD_BYTES + PASSWORD_FRAME_END.len();

const HEX: &[u8; 16] = b"0123456789abcdef";

/// The frame that answers [`RootReply::Password`]:
/// `{"op":"password","hex":"<the password's bytes, as lowercase hex>"}`,
/// built in a [`Secret`] that is exactly its size. None for a password longer
/// than [`MAX_PASSWORD_BYTES`].
pub fn password_frame(password: &[u8]) -> Option<Secret> {
    if password.len() > MAX_PASSWORD_BYTES {
        return None;
    }
    let mut frame = Secret::with_capacity(PASSWORD_FRAME_START.len() + 2 * password.len() + PASSWORD_FRAME_END.len());
    frame.extend_from_slice(PASSWORD_FRAME_START);
    for byte in password {
        frame.push(HEX[usize::from(byte >> 4)]);
        frame.push(HEX[usize::from(byte & 0x0f)]);
    }
    frame.extend_from_slice(PASSWORD_FRAME_END);
    Some(frame)
}

fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

/// The password a [`password_frame`] carries, or None when the frame is not
/// exactly one. Nothing of it is copied anywhere but the [`Secret`] returned.
pub fn password_from_frame(frame: &[u8]) -> Option<Secret> {
    let hex = frame
        .strip_prefix(PASSWORD_FRAME_START)?
        .strip_suffix(PASSWORD_FRAME_END)?;
    let (pairs, odd) = hex.as_chunks::<2>();
    if !odd.is_empty() || pairs.len() > MAX_PASSWORD_BYTES {
        return None;
    }
    let mut password = Secret::with_capacity(pairs.len());
    for pair in pairs {
        password.push((hex_value(pair[0])? << 4) | hex_value(pair[1])?);
    }
    Some(password)
}

/// Decision returned by Fulcrum on its root-only ask socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FulcrumAskDecision {
    Yes,
    No,
}

/// `caller` of a [`FulcrumAskRequest::Ask`] for the person's own program: its
/// ask draws at once as a centered overlay on the active display.
pub const FULCRUM_CALLER_PERSON: &str = "person";

/// `caller` of a [`FulcrumAskRequest::Ask`] for a Lever thread, named in
/// `thread`: its ask draws only over the Agent's surface, never brings the
/// surface up, and shows in the mark.
pub const FULCRUM_CALLER_THREAD: &str = "thread";

/// Request sent by `crowbar-root-helper` to Fulcrum over `--root-helper-socket`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FulcrumAskRequest {
    Ask {
        id: String,
        /// [`FULCRUM_CALLER_PERSON`] or [`FULCRUM_CALLER_THREAD`].
        caller: String,
        /// The thread's ID, present exactly when `caller` is
        /// [`FULCRUM_CALLER_THREAD`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        act: AskAct,
    },
    Cancel {
        id: String,
    },
    /// What YOLO mode's record says. Sent when the root helper
    /// connects, and once in answer to each [`FulcrumEvent::Yolo`].
    Yolo {
        state: YoloState,
        /// The deadline of a timed YOLO mode, in Unix seconds (UTC). Absent
        /// when YOLO mode is off, or on until turned off.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<u64>,
    },
}

/// `state` of a YOLO mode request or event: on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YoloState {
    On,
    Off,
}

/// YOLO mode as its record holds it: off, on until a deadline,
/// or on until the person turns it off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YoloMode {
    Off,
    /// On until `until`, in Unix seconds (UTC).
    Timed {
        until: u64,
    },
    UntilOff,
}

impl YoloMode {
    /// The mode a `state` and `until` on the wire stand for, or `None` for a
    /// YOLO mode that is off and has a deadline.
    pub fn from_wire(state: YoloState, until: Option<u64>) -> Option<Self> {
        match (state, until) {
            (YoloState::Off, None) => Some(Self::Off),
            (YoloState::Off, Some(_)) => None,
            (YoloState::On, Some(until)) => Some(Self::Timed { until }),
            (YoloState::On, None) => Some(Self::UntilOff),
        }
    }

    /// The `state` and `until` this mode is written as.
    pub fn to_wire(self) -> (YoloState, Option<u64>) {
        match self {
            Self::Off => (YoloState::Off, None),
            Self::Timed { until } => (YoloState::On, Some(until)),
            Self::UntilOff => (YoloState::On, None),
        }
    }
}

/// A message Fulcrum sends the root helper unprompted, only on the
/// connection that last sent a [`FulcrumAskRequest::Yolo`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum FulcrumEvent {
    /// YOLO mode went on or off by the person's word or its deadline. The root helper
    /// records it, then sends a [`FulcrumAskRequest::Yolo`] with what the
    /// record now says.
    Yolo {
        state: YoloState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<u64>,
    },
}

impl FulcrumAskRequest {
    /// The request that tells Fulcrum YOLO mode's record says `mode`.
    pub fn yolo(mode: YoloMode) -> Self {
        let (state, until) = mode.to_wire();
        Self::Yolo { state, until }
    }

    /// The ask Fulcrum is sent for `caller`, with the exact `act`.
    pub fn ask_for(id: String, caller: &CallerIdentity, act: AskAct) -> Self {
        match caller {
            CallerIdentity::Person => Self::Ask {
                id,
                caller: FULCRUM_CALLER_PERSON.to_string(),
                thread: None,
                act,
            },
            CallerIdentity::Thread { thread_id } => Self::Ask {
                id,
                caller: FULCRUM_CALLER_THREAD.to_string(),
                thread: Some(thread_id.clone()),
                act,
            },
        }
    }
}

/// Reply sent by Fulcrum to `crowbar-root-helper` over `--root-helper-socket`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
pub enum FulcrumAskReply {
    Ask {
        id: String,
        decision: FulcrumAskDecision,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// The act the person was shown, as Fulcrum echoes it.
        act: AskAct,
    },
    Ok,
    Error {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_core_is_named_for_its_program_and_no_name_leaves_the_cores() {
        for (name, program) in [
            ("core.crowbar-lever.812.1765300000", "crowbar-lever"),
            ("core.gnome-keyring-d.31.1765300001", "gnome-keyring-d"),
            ("core.my.app+1.4.5", "my.app+1"),
            ("core..._.._etc_x_y.42.1765300000", ".._.._etc_x_y"),
            ("core.unnamed.1.2", "unnamed"),
        ] {
            assert_eq!(core_program(name), Some(program), "{name}");
        }
        for name in [
            "",
            "core",
            "core.",
            "core.sleep.812",
            "core.sleep.812.1765300000.part",
            "core.sleep.x.1765300000",
            "core.sleep.812.",
            "core..812.1765300000",
            "core.a/b.812.1765300000",
            "core.../../etc/shadow.1.2",
            "core.sl eep.812.1765300000",
            "lock.sleep.812.1765300000",
            "core.abcdefghijklmnopqrstuvwxyz0123456.1.2",
            "core.sleep.812.123456789012345678901",
        ] {
            assert_eq!(core_program(name), None, "{name:?}");
        }
    }
    use serde_json::json;

    #[test]
    fn request_and_reply_variants_round_trip_strictly() {
        let requests = [
            RootRequest::Status { thread_id: None },
            RootRequest::Status {
                thread_id: Some("t-0123456789ab".into()),
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Command {
                    argv: vec!["/usr/bin/true".into()],
                    cwd: "/".into(),
                },
                thread_id: Some("t-abcdef012345".into()),
            },
            RootRequest::Batch {
                acts: vec![
                    RootAct::Action {
                        thing: "software".into(),
                        act: "install".into(),
                        args: json!({"packages": ["ripgrep"]}),
                    },
                    RootAct::Command {
                        argv: vec!["/usr/bin/xbps-install".into(), "-S".into()],
                        cwd: "/".into(),
                    },
                ],
                thread_id: None,
            },
        ];
        for req in requests {
            let encoded = serde_json::to_vec(&req).unwrap();
            let decoded: RootRequest = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(decoded, req);
        }

        let omitted_args: RootRequest = serde_json::from_value(json!({
            "op": "act",
            "act": { "kind": "action", "thing": "snapshots", "act": "list" }
        }))
        .unwrap();
        assert_eq!(
            omitted_args,
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({}),
                },
                thread_id: None,
            }
        );

        let replies = [
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Person,
            },
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-0123456789ab".into(),
                },
            },
            RootReply::Step {
                step: UpdateStep::Snapshot,
                state: UpdateStepState::Done,
                app: None,
                label: Some("update-20261225-150500".into()),
                message: None,
            },
            RootReply::Step {
                step: UpdateStep::App,
                state: UpdateStepState::Failed,
                app: Some("spotify".into()),
                label: None,
                message: Some("No such package.".into()),
            },
            RootReply::YourTurn {
                restart: vec![RestartReason::Kernel],
                packages: vec!["libmid".into()],
            },
            RootReply::Ok {
                result: json!({"snapshots": [], "pending": null}),
            },
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                message: "Refused".into(),
            },
        ];
        for reply in replies {
            let encoded = serde_json::to_vec(&reply).unwrap();
            let decoded: RootReply = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(decoded, reply);
        }
    }

    #[test]
    fn unknown_fields_are_rejected_in_requests_and_replies() {
        assert!(
            serde_json::from_value::<RootRequest>(json!({
                "op": "status",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<RootRequest>(json!({
                "op": "act",
                "act": { "kind": "action", "thing": "snapshots", "act": "list", "sudo": true }
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<RootReply>(json!({
                "reply": "ok",
                "result": {},
                "extra": 1
            }))
            .is_err()
        );
    }

    #[test]
    fn caller_audit_labels_are_single_tokens() {
        assert_eq!(CallerIdentity::Person.audit_label(), "person");
        assert_eq!(
            CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            }
            .audit_label(),
            "thread:t-0123456789ab"
        );
    }

    #[test]
    fn output_and_fulcrum_ask_frames_round_trip_and_validate_package_names() {
        let running: RootReply = serde_json::from_value(serde_json::json!({"reply": "running"})).unwrap();
        assert_eq!(running, RootReply::Running);
        let out = RootReply::Output {
            stream: OutputStream::Stdout,
            text: "Installing ripgrep...\n".into(),
        };
        let decoded: RootReply = serde_json::from_slice(&serde_json::to_vec(&out).unwrap()).unwrap();
        assert_eq!(decoded, out);

        let install = AskAct::One(ActWords {
            title: "Install software".into(),
            sentence: None,
            rows: vec![ActRow::machine("Packages", "ripgrep")],
        });
        let ask = FulcrumAskRequest::ask_for("ask-1".into(), &CallerIdentity::Person, install.clone());
        let encoded = serde_json::to_value(&ask).unwrap();
        assert_eq!(
            encoded,
            json!({
                "op": "ask",
                "id": "ask-1",
                "caller": "person",
                "act": {"title": "Install software", "rows": [{"label": "Packages", "value": "ripgrep", "machine": true}]}
            })
        );
        let decoded_ask: FulcrumAskRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded_ask, ask);

        let command = AskAct::One(ActWords {
            title: "Run a command as root".into(),
            sentence: None,
            rows: vec![ActRow::machine("Command", "/usr/bin/true"), ActRow::machine("In", "/")],
        });
        let thread_ask = FulcrumAskRequest::ask_for(
            "ask-2".into(),
            &CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into(),
            },
            command.clone(),
        );
        assert_eq!(
            serde_json::to_value(&thread_ask).unwrap(),
            json!({
                "op": "ask",
                "id": "ask-2",
                "caller": "thread",
                "thread": "t-0123456789ab",
                "act": serde_json::to_value(&command).unwrap()
            })
        );

        let reply = FulcrumAskReply::Ask {
            id: "ask-1".into(),
            decision: FulcrumAskDecision::Yes,
            reason: None,
            act: install,
        };
        let decoded_reply: FulcrumAskReply = serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap();
        assert_eq!(decoded_reply, reply);
        assert!(
            serde_json::from_value::<FulcrumAskReply>(
                json!({"reply": "ask", "id": "ask-1", "decision": "yes", "act": "action: software install"})
            )
            .is_err(),
            "an act is never one string"
        );

        assert!(is_valid_xbps_package_name("ripgrep"));
        assert!(is_valid_xbps_package_name("libc++"));
        assert!(is_valid_xbps_package_name("python3-3.13.0_1"));
        for bad in ["", "-y", "--repository", "./foo", "a b", "foo/bar", "pkg;rm"] {
            assert!(!is_valid_xbps_package_name(bad), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn service_names_cannot_name_a_path_or_an_option() {
        for good in [
            "sshd",
            "crowbar-pipewire",
            "agetty-tty1",
            "getty@tty1",
            "a.b_c",
            "_worker",
            "@worker",
            &"a".repeat(64),
        ] {
            assert!(is_valid_service_name(good), "{good:?} should be accepted");
        }
        for bad in [
            "",
            ".",
            "..",
            "../sshd",
            "/var/service/sshd",
            "-r",
            ".hidden",
            "a b",
            "a/b",
            "sshd\n",
            "caf\u{e9}",
            &"a".repeat(65),
        ] {
            assert!(!is_valid_service_name(bad), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn a_service_base_keeps_up_may_be_started_and_never_stopped_restarted_or_turned_off() {
        for (name, _) in KEPT_UP_SERVICES {
            assert!(is_valid_service_name(name), "{name}");
            assert_eq!(service_act_refusal("start", name), None, "{name}");
            assert_eq!(service_act_refusal("enable", name), None, "{name}");
            for act in ["stop", "restart", "disable"] {
                let reason = service_act_refusal(act, name).unwrap();
                assert!(reason.contains(name), "{reason}");
                assert!(reason.contains("never stopped, restarted or turned off"), "{reason}");
            }
        }
        for name in [
            "crowbar-compositor",
            "crowbar-shell",
            "crowbar-launcher",
            "crowbar-unlock",
            "crowbar-root-helper",
            "crowbar-lever",
            "crowbar-monitor-status",
            "seatd",
            "dbus",
            "udevd",
        ] {
            assert!(kept_up_service(name).is_some(), "{name} must be kept up");
        }
        for name in ["crowbar-pipewire", "sshd", "dhcpcd", "iwd", "bluetoothd", "agetty-tty1"] {
            assert_eq!(kept_up_service(name), None, "{name}");
            for act in ServiceAct::ALL.map(ServiceAct::name) {
                assert_eq!(service_act_refusal(act, name), None, "{act} {name}");
            }
        }
    }

    #[test]
    fn a_password_frame_carries_any_password_as_hex_and_nothing_else() {
        let password = "t\u{e9}st-only \"pw\"\\\n".as_bytes();
        let frame = password_frame(password).unwrap();
        assert_eq!(
            frame.len(),
            frame.capacity(),
            "the frame is built in exactly its own room"
        );
        let text = std::str::from_utf8(frame.as_bytes()).unwrap();
        assert!(text.starts_with(r#"{"op":"password","hex":"74c3a9"#), "{text}");
        let parsed: serde_json::Value = serde_json::from_slice(frame.as_bytes()).unwrap();
        assert_eq!(parsed["op"], "password");
        assert!(!text.contains("st-only"), "no byte of the password is in it as itself");
        assert_eq!(password_from_frame(frame.as_bytes()).unwrap().as_bytes(), password);
        assert_eq!(
            password_from_frame(password_frame(b"").unwrap().as_bytes())
                .unwrap()
                .as_bytes(),
            b""
        );

        for bad in [
            &br#"{"op":"password","hex":"6"}"#[..],
            br#"{"op":"password","hex":"6G"}"#,
            br#"{"op":"password","hex":"6A"}"#,
            br#"{"hex":"61","op":"password"}"#,
            br#"{"op":"password","hex":"61","x":1}"#,
            br#" {"op":"password","hex":"61"}"#,
            br#"{"op":"password","password":"a"}"#,
        ] {
            assert!(password_from_frame(bad).is_none(), "{}", String::from_utf8_lossy(bad));
        }
        assert!(password_frame(&[b'a'; MAX_PASSWORD_BYTES]).is_some());
        assert!(password_frame(&[b'a'; MAX_PASSWORD_BYTES + 1]).is_none());
        let longest = password_frame(&[b'a'; MAX_PASSWORD_BYTES]).unwrap();
        assert_eq!(longest.len(), MAX_PASSWORD_FRAME);
        assert_eq!(
            password_from_frame(longest.as_bytes()).unwrap().len(),
            MAX_PASSWORD_BYTES
        );
        let mut too_long = PASSWORD_FRAME_START.to_vec();
        too_long.extend(std::iter::repeat_n(b'6', 2 * (MAX_PASSWORD_BYTES + 1)));
        too_long.extend_from_slice(PASSWORD_FRAME_END);
        assert!(password_from_frame(&too_long).is_none());
    }

    #[test]
    fn the_password_reply_round_trips_strictly() {
        let reply = RootReply::Password {
            act: "Install software\nPackages: tree".into(),
            account: "crowbar".into(),
            wrong: true,
        };
        let encoded = serde_json::to_value(&reply).unwrap();
        assert_eq!(
            encoded,
            json!({"reply": "password", "act": "Install software\nPackages: tree", "account": "crowbar", "wrong": true})
        );
        assert_eq!(serde_json::from_value::<RootReply>(encoded).unwrap(), reply);
        assert!(
            serde_json::from_value::<RootReply>(
                json!({"reply": "password", "act": "a", "account": "b", "wrong": false, "password": "x"})
            )
            .is_err()
        );
    }

    #[test]
    fn snapshot_labels_cannot_name_a_path_or_an_option() {
        assert!(is_valid_snapshot_label("Before_update-2"));
        assert!(is_valid_snapshot_label(&"a".repeat(48)));
        for bad in [
            "",
            ".",
            "..",
            "../home",
            "etc/passwd",
            "-r",
            "_x",
            "X\n",
            "a b",
            "caf\u{e9}",
            &"a".repeat(49),
        ] {
            assert!(!is_valid_snapshot_label(bad), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn yolo_mode_round_trips_its_wire_form_and_an_off_with_a_deadline_is_no_mode() {
        for mode in [YoloMode::Off, YoloMode::Timed { until: 1 }, YoloMode::UntilOff] {
            let (state, until) = mode.to_wire();
            assert_eq!(YoloMode::from_wire(state, until), Some(mode));
        }
        assert_eq!(YoloMode::from_wire(YoloState::Off, Some(1)), None);
        for bad in [
            json!({"op": "yolo", "state": "on", "until": 1, "for": "ever"}),
            json!({"op": "yolo", "state": "maybe"}),
            json!({"op": "yolo", "state": "on", "until": -1}),
        ] {
            assert!(
                serde_json::from_value::<FulcrumAskRequest>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        for bad in [
            json!({"event": "yolo", "state": "on", "until": "tomorrow"}),
            json!({"event": "yolo", "state": "off", "why": "done"}),
            json!({"event": "other"}),
        ] {
            assert!(serde_json::from_value::<FulcrumEvent>(bad.clone()).is_err(), "{bad}");
        }
    }

    macro_rules! ask_contract {
        ($message:literal) => {
            (
                concat!($message, ".json"),
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../compositor/tests/fixtures/root-helper-ask/",
                    $message,
                    ".json"
                )),
            )
        };
    }

    #[test]
    fn fulcrum_ask_requests_and_replies_are_those_of_fulcrums_ask_contract() {
        const PERSONS_ASK: &str = "rh-4242-1";
        const THREADS_ASK: &str = "rh-4242-2";
        let install = |package: &str| ActWords {
            title: "Install software".into(),
            sentence: None,
            rows: vec![
                ActRow::machine("Packages", package),
                ActRow::machine("Command", format!("/usr/bin/xbps-install -y -- {package}")),
                ActRow::machine("Then", format!("/usr/bin/xbps-pkgdb -m manual -- {package}")),
            ],
        };
        let restart = ActWords {
            title: "Restart the machine".into(),
            sentence: Some("The machine restarts now, and apps close without saving.".into()),
            rows: vec![ActRow::machine("Command", "/usr/bin/reboot")],
        };
        let persons_act = AskAct::One(install("tree"));
        let threads_act = AskAct::One(install("ripgrep"));
        let persons_batch = AskAct::batch(2, vec![install("tree"), restart]);
        let persons_update = AskAct::Batch(BatchWords {
            require_person: false,
            title: "Update everything".into(),
            acts: vec![
                ActWords {
                    title: "Take a snapshot".into(),
                    sentence: Some(
                        "A read-only snapshot of the system files. Your home is not in it. If it cannot be made, nothing is updated."
                            .into(),
                    ),
                    rows: vec![
                        ActRow::machine("Label", "update-20261225-150500"),
                        ActRow::machine("Then removes", "update-20261209-184800"),
                    ],
                },
                ActWords {
                    title: "Update all software".into(),
                    sentence: None,
                    rows: vec![
                        ActRow::machine("Command", "/usr/bin/xbps-install -Suy xbps"),
                        ActRow::machine("Then", "/usr/bin/xbps-install -Suy"),
                    ],
                },
                ActWords {
                    title: "Install software".into(),
                    sentence: None,
                    rows: vec![
                        ActRow::machine("For", "spotify"),
                        ActRow::machine("Packages", "nss"),
                        ActRow::machine("Command", "/usr/bin/xbps-install -y -- nss"),
                        ActRow::machine("Then", "/usr/bin/xbps-pkgdb -m manual -- nss"),
                    ],
                },
                ActWords {
                    title: "Clean up".into(),
                    sentence: Some("Runs only when the software above was updated.".into()),
                    rows: vec![
                        ActRow::machine("Old kernels", "6.18.60_1"),
                        ActRow::machine("Unused packages", "libmid"),
                        ActRow::words("Downloads", "Every package file in /var/cache/xbps"),
                    ],
                },
            ],
        });
        const YOLO_UNTIL: u64 = 1_765_310_400;
        let thread = CallerIdentity::Thread {
            thread_id: "t-0123456789ab".into(),
        };
        let answer = |id: &str, decision, reason: Option<&str>, act: &AskAct| FulcrumAskReply::Ask {
            id: id.into(),
            decision,
            reason: reason.map(str::to_string),
            act: act.clone(),
        };
        let mut read = std::collections::BTreeSet::new();

        let (delegated, written) = ask_contract!("ask.delegate.request");
        let request: FulcrumAskRequest = serde_json::from_str(written).unwrap();
        let FulcrumAskRequest::Ask { act: selection, .. } = &request else {
            panic!()
        };
        assert!(selection.requires_person());
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            serde_json::from_str::<Value>(written).unwrap()
        );
        read.insert(delegated);
        let (longest, written) = ask_contract!("ask.files.request");
        let ask: FulcrumAskRequest = serde_json::from_str(written).unwrap();
        assert_eq!(
            serde_json::to_value(&ask).unwrap(),
            serde_json::from_str::<Value>(written).unwrap()
        );
        read.insert(longest);

        for ((file, written), request) in [
            (
                ask_contract!("ask.person.request"),
                FulcrumAskRequest::ask_for(PERSONS_ASK.into(), &CallerIdentity::Person, persons_act.clone()),
            ),
            (
                ask_contract!("ask.thread.request"),
                FulcrumAskRequest::ask_for(THREADS_ASK.into(), &thread, threads_act.clone()),
            ),
            (
                ask_contract!("ask.batch.request"),
                FulcrumAskRequest::ask_for("rh-4242-3".into(), &CallerIdentity::Person, persons_batch),
            ),
            (
                ask_contract!("ask.update.request"),
                FulcrumAskRequest::ask_for("rh-4242-5".into(), &CallerIdentity::Person, persons_update),
            ),
            (
                ask_contract!("cancel.request"),
                FulcrumAskRequest::Cancel { id: PERSONS_ASK.into() },
            ),
            (
                ask_contract!("yolo.off.request"),
                FulcrumAskRequest::yolo(YoloMode::Off),
            ),
            (
                ask_contract!("yolo.timed.request"),
                FulcrumAskRequest::yolo(YoloMode::Timed { until: YOLO_UNTIL }),
            ),
            (
                ask_contract!("yolo.until-off.request"),
                FulcrumAskRequest::yolo(YoloMode::UntilOff),
            ),
        ] {
            assert_eq!(
                serde_json::to_value(&request).unwrap(),
                serde_json::from_str::<Value>(written).unwrap(),
                "{file}"
            );
            read.insert(file);
        }

        let (refusal, refused) = ask_contract!("error.reply");
        let refused_because = serde_json::from_str::<Value>(refused).unwrap()["message"]
            .as_str()
            .unwrap()
            .to_string();
        for ((file, written), reply) in [
            (
                ask_contract!("ask.yes.reply"),
                answer(PERSONS_ASK, FulcrumAskDecision::Yes, None, &persons_act),
            ),
            (
                ask_contract!("ask.yes.delegate.reply"),
                answer("rh-4242-6", FulcrumAskDecision::Yes, None, selection),
            ),
            (
                ask_contract!("ask.no.refused.reply"),
                answer(PERSONS_ASK, FulcrumAskDecision::No, Some("refused"), &persons_act),
            ),
            (
                ask_contract!("ask.no.stopped.reply"),
                answer(THREADS_ASK, FulcrumAskDecision::No, Some("stopped"), &threads_act),
            ),
            (
                ask_contract!("ask.no.no-trusted-fonts.reply"),
                answer(
                    PERSONS_ASK,
                    FulcrumAskDecision::No,
                    Some("no-trusted-fonts"),
                    &persons_act,
                ),
            ),
            (
                ask_contract!("ask.yes.yolo-mode.reply"),
                answer(PERSONS_ASK, FulcrumAskDecision::Yes, Some("yolo-mode"), &persons_act),
            ),
            (
                ask_contract!("ask.yes.root-allowance.reply"),
                answer(
                    THREADS_ASK,
                    FulcrumAskDecision::Yes,
                    Some("root-allowance"),
                    &threads_act,
                ),
            ),
            (ask_contract!("cancel.reply"), FulcrumAskReply::Ok),
            (ask_contract!("yolo.reply"), FulcrumAskReply::Ok),
            (
                (refusal, refused),
                FulcrumAskReply::Error {
                    message: refused_because,
                },
            ),
        ] {
            assert_eq!(
                serde_json::from_str::<FulcrumAskReply>(written).unwrap(),
                reply,
                "{file}"
            );
            read.insert(file);
        }

        for ((file, written), mode) in [
            (ask_contract!("yolo.off.event"), YoloMode::Off),
            (ask_contract!("yolo.timed.event"), YoloMode::Timed { until: YOLO_UNTIL }),
            (ask_contract!("yolo.until-off.event"), YoloMode::UntilOff),
        ] {
            let FulcrumEvent::Yolo { state, until } = serde_json::from_str::<FulcrumEvent>(written).unwrap();
            assert_eq!(YoloMode::from_wire(state, until), Some(mode), "{file}");
            read.insert(file);
        }

        let unread: Vec<String> = std::fs::read_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/root-helper-ask/"
        ))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|file| file != "README.md" && !read.contains(file.as_str()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
        assert_eq!(unread, ["update.reply.json", "update.request.json"]);
    }
}
