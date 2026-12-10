//! YOLO mode's record (ADR 0073): one sudoers rule, written and removed by
//! the root helper alone.
//!
//! While YOLO mode is on, the rule file holds exactly one line,
//! `<account> ALL=(ALL:ALL) NOPASSWD: ALL` until the person turns it off, or
//! `<account> ALL=(ALL:ALL) NOTAFTER=YYYYMMDDHHMMSSZ NOPASSWD: ALL` until a
//! deadline in UTC, owned by root and mode `0440`. While it is off there is
//! no file.
//!
//! A file at the rule's path that is not exactly such a rule, with that owner
//! and mode, is unknown, and sudo may still obey it. Only the root helper's
//! own rule is ever told to Fulcrum as on, since only the person's yes turns
//! YOLO mode on, and only it lifts the root helper's password. When the
//! record is read for Fulcrum, the root helper removes an unknown file or
//! symbolic link there, logs it, and tells Fulcrum YOLO mode is off. If it
//! cannot remove it, it logs that sudo may still obey it, and tells Fulcrum
//! off all the same, and tries the removal again on its next connect, or
//! when the person turns YOLO mode on and then off. Anything else
//! there, such as a directory, sudo does not read: it is logged and left, and
//! YOLO mode is off. A file the root helper cannot read is never removed for
//! it: it is logged and left, and YOLO mode is off.

use crowbar_ipc::root_helper::YoloMode;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// The longest a timed YOLO mode may run from when it is recorded: a day,
/// the longest the person may pick, and a little for the clocks of the two
/// ends to differ.
pub(super) const MAX_TIMED_SECONDS: u64 = 24 * 60 * 60 + 5 * 60;

/// The longest rule file read before it is called unknown.
const MAX_RULE_BYTES: u64 = 512;

const RULE_MODE: u32 = 0o440;

const RULE_HEAD: &str = " ALL=(ALL:ALL) ";
const RULE_TAIL: &str = "NOPASSWD: ALL\n";

/// Checks a candidate rule file before it takes effect.
pub(super) type RuleCheck = Box<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;

/// Where the record's log lines go.
pub(super) type RecordLog = Box<dyn Fn(&str) + Send + Sync>;

/// Makes a change to the rule's directory last through a crash.
pub(super) type DirSync = Box<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// What the file at the rule's path holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Recorded {
    Mode(YoloMode),
    /// Something the root helper did not write, and why it is not a rule:
    /// a symbolic link, or a file it read and found is not its own rule.
    Unknown(String),
    /// A file the root helper could not read, and why.
    Unreadable(String),
}

/// YOLO mode's record, kept at one sudoers rule file.
pub(super) struct YoloRecord {
    path: PathBuf,
    account: String,
    owner: (u32, u32),
    check: RuleCheck,
    log: RecordLog,
    sync_dir: DirSync,
    writing: Mutex<()>,
}

/// The seconds since the Unix epoch now.
pub(super) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

const VISUDO: &str = "/usr/bin/visudo";

/// Checks `path` with `visudo -c -f`, as sudo would read it.
pub(super) fn visudo_check(path: &Path) -> Result<(), String> {
    visudo_check_with(VISUDO, path)
}

/// Checks `path` with the `visudo` at `program`.
pub(super) fn visudo_check_with(program: &str, path: &Path) -> Result<(), String> {
    let out = Command::new(program)
        .args(["-c", "-f"])
        .arg(path)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("visudo did not run: {err}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "visudo refused the rule: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Whether `name` is an account name the rule may name: lower case, as
/// `useradd` makes them.
pub(super) fn is_safe_account(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some((first, rest)) = bytes.split_first() else {
        return false;
    };
    rest.len() <= 31
        && (first.is_ascii_lowercase() || *first == b'_')
        && rest
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

/// The rule that records `mode` for `account`, or `None` when YOLO mode is
/// off or the account name is not safe to write.
pub(super) fn rule_for(account: &str, mode: YoloMode) -> Option<String> {
    if !is_safe_account(account) {
        return None;
    }
    match mode {
        YoloMode::Off => None,
        YoloMode::UntilOff => Some(format!("{account}{RULE_HEAD}{RULE_TAIL}")),
        YoloMode::Timed { until } => Some(format!("{account}{RULE_HEAD}NOTAFTER={} {RULE_TAIL}", notafter(until))),
    }
}

/// The mode `text` records for `account`, when it is exactly a rule
/// [`rule_for`] writes.
pub(super) fn mode_of_rule(account: &str, text: &str) -> Option<YoloMode> {
    let spec = text
        .strip_prefix(account)?
        .strip_prefix(RULE_HEAD)?
        .strip_suffix(RULE_TAIL)?;
    let mode = if spec.is_empty() {
        YoloMode::UntilOff
    } else {
        let stamp = spec.strip_prefix("NOTAFTER=")?.strip_suffix(' ')?;
        YoloMode::Timed {
            until: notafter_seconds(stamp)?,
        }
    };
    (rule_for(account, mode).as_deref() == Some(text)).then_some(mode)
}

/// `until` as sudo's `NOTAFTER` writes a time: `YYYYMMDDHHMMSSZ`, in UTC.
pub(super) fn notafter(until: u64) -> String {
    let days = until / 86_400;
    let of_day = until % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}{:02}{:02}{:02}Z",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

/// The Unix seconds a `YYYYMMDDHHMMSSZ` stamp names, when it is one
/// [`notafter`] writes.
pub(super) fn notafter_seconds(stamp: &str) -> Option<u64> {
    let digits = stamp.strip_suffix('Z')?;
    if digits.len() != 14 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let field = |range: std::ops::Range<usize>| digits[range].parse::<u64>().ok();
    let (year, month, day) = (field(0..4)?, field(4..6)?, field(6..8)?);
    let (hour, minute, second) = (field(8..10)?, field(10..12)?, field(12..14)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59
    {
        return None;
    }
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    (notafter(seconds) == stamp).then_some(seconds)
}

fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year / 400;
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

fn sync_directory(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

impl YoloRecord {
    /// The record at `path` for the person's `account`, whose rule file is
    /// owned by `owner` (user, group), checked by `check` before it takes
    /// effect, with its log lines sent to `log`.
    pub(super) fn new(path: PathBuf, account: String, owner: (u32, u32), check: RuleCheck, log: RecordLog) -> Self {
        Self {
            path,
            account,
            owner,
            check,
            log,
            sync_dir: Box::new(sync_directory),
            writing: Mutex::new(()),
        }
    }

    /// The record with `sync_dir` in place of syncing the rule's directory.
    #[cfg(test)]
    pub(super) fn with_dir_sync(mut self, sync_dir: DirSync) -> Self {
        self.sync_dir = sync_dir;
        self
    }

    fn dir(&self) -> &Path {
        self.path.parent().unwrap_or_else(|| Path::new("."))
    }

    /// What the file at the rule's path holds now. No file is YOLO mode off.
    /// It is opened without following a symbolic link or waiting on a FIFO,
    /// and what it is is read from the open file.
    pub(super) fn read(&self) -> Recorded {
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.path);
        let file = match opened {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Recorded::Mode(YoloMode::Off),
            Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
                return Recorded::Unknown("a symbolic link".into());
            }
            Err(err) => return Recorded::Unreadable(err.to_string()),
        };
        let meta = match file.metadata() {
            Ok(meta) => meta,
            Err(err) => return Recorded::Unreadable(err.to_string()),
        };
        if !meta.file_type().is_file() {
            return Recorded::Unknown("not a regular file".into());
        }
        if meta.mode() & 0o7777 != RULE_MODE || (meta.uid(), meta.gid()) != self.owner {
            return Recorded::Unknown(format!(
                "owner {}:{} mode {:o}, not {}:{} mode {RULE_MODE:o}",
                meta.uid(),
                meta.gid(),
                meta.mode() & 0o7777,
                self.owner.0,
                self.owner.1
            ));
        }
        let mut bytes = Vec::new();
        if let Err(err) = file.take(MAX_RULE_BYTES + 1).read_to_end(&mut bytes) {
            return Recorded::Unreadable(err.to_string());
        }
        let Ok(text) = String::from_utf8(bytes) else {
            return Recorded::Unknown("not UTF-8".into());
        };
        mode_of_rule(&self.account, &text).map_or_else(
            || Recorded::Unknown("not a rule the root helper writes".into()),
            Recorded::Mode,
        )
    }

    /// Whether YOLO mode is on by the record at `now`: a rule the root
    /// helper wrote, and not past its deadline.
    pub(super) fn is_on(&self, now: u64) -> bool {
        match self.read() {
            Recorded::Mode(YoloMode::UntilOff) => true,
            Recorded::Mode(YoloMode::Timed { until }) => until > now,
            Recorded::Mode(YoloMode::Off) | Recorded::Unknown(_) | Recorded::Unreadable(_) => false,
        }
    }

    /// What the record says at `now`, as Fulcrum is told it. A timed rule
    /// past its deadline is removed, and is off. An unknown file is removed,
    /// and is off whether or not its removal succeeds. A file that cannot be
    /// read is left, and is off.
    pub(super) fn says(&self, now: u64) -> YoloMode {
        let _writing = self.writing.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match self.read() {
            Recorded::Mode(YoloMode::Timed { until }) if until <= now => {
                self.remove_past(until);
                YoloMode::Off
            }
            Recorded::Mode(mode) => mode,
            Recorded::Unknown(why) => self.remove_unknown(&why),
            Recorded::Unreadable(why) => {
                (self.log)(&format!("op=yolo outcome=unreadable_record:left detail={why}"));
                YoloMode::Off
            }
        }
    }

    /// Removes a timed rule past its deadline at `now`, and nothing else.
    pub(super) fn end_if_past(&self, now: u64) {
        let _writing = self.writing.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Recorded::Mode(YoloMode::Timed { until }) = self.read()
            && until <= now
        {
            self.remove_past(until);
        }
    }

    /// Removes the file at the rule's path, then syncs its directory so the
    /// removal outlasts a crash. Returns whether there was a file.
    fn remove_rule(&self) -> io::Result<bool> {
        let removed = match fs::remove_file(&self.path) {
            Ok(()) => true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err),
        };
        (self.sync_dir)(self.dir())
            .map_err(|err| io::Error::new(err.kind(), format!("could not sync the rule's directory: {err}")))?;
        Ok(removed)
    }

    fn remove_past(&self, until: u64) {
        match self.remove_rule() {
            Ok(true) => (self.log)(&format!("op=yolo outcome=off:deadline until={until}")),
            Ok(false) => {}
            Err(err) => (self.log)(&format!(
                "op=yolo outcome=error:remove_failed until={until} detail={err}"
            )),
        }
    }

    fn remove_unknown(&self, why: &str) -> YoloMode {
        match fs::symlink_metadata(&self.path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return YoloMode::Off,
            Ok(meta) if !meta.file_type().is_file() && !meta.file_type().is_symlink() => {
                (self.log)(&format!("op=yolo outcome=unknown_record:left detail={why}"));
                return YoloMode::Off;
            }
            Ok(_) | Err(_) => {}
        }
        match self.remove_rule() {
            Ok(true) => {
                (self.log)(&format!("op=yolo outcome=unknown_record:removed detail={why}"));
                YoloMode::Off
            }
            Ok(false) => YoloMode::Off,
            Err(err) => {
                (self.log)(&format!(
                    "op=yolo outcome=unknown_record:remove_failed detail={why}; {err}"
                ));
                if fs::symlink_metadata(&self.path).is_ok() {
                    (self.log)(&format!(
                        "op=yolo outcome=unknown_record:still_there detail=sudo may still obey {}; YOLO mode is told off; the helper tries again on its next connect, and the person turning YOLO mode on and then off replaces and removes it",
                        self.path.display()
                    ));
                }
                YoloMode::Off
            }
        }
    }

    /// Records `mode`, the person's word, at `now`: writes the rule, or
    /// removes it for off. A timed mode must end after `now` and within
    /// [`MAX_TIMED_SECONDS`] of it.
    pub(super) fn set(&self, mode: YoloMode, now: u64) -> Result<(), String> {
        let _writing = self.writing.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let YoloMode::Timed { until } = mode
            && (until <= now || until - now > MAX_TIMED_SECONDS)
        {
            return Err(format!(
                "a timed YOLO mode must end within {MAX_TIMED_SECONDS} seconds from now ({now}), not at {until}"
            ));
        }
        let prior = match self.read() {
            Recorded::Unknown(why) => Some(("unknown_record", why)),
            Recorded::Unreadable(why) => Some(("unreadable_record", why)),
            Recorded::Mode(_) => None,
        };
        let (done, failed, changed) = match mode {
            YoloMode::Off => (
                "removed",
                "remove_failed",
                self.remove_rule()
                    .map(drop)
                    .map_err(|err| format!("could not remove the rule: {err}")),
            ),
            YoloMode::Timed { .. } | YoloMode::UntilOff => (
                "replaced",
                "replace_failed",
                rule_for(&self.account, mode)
                    .ok_or_else(|| format!("the account name {:?} is not one a rule may name", self.account))
                    .and_then(|rule| self.replace_with(&rule)),
            ),
        };
        if let Some((kind, why)) = prior {
            match &changed {
                Ok(()) => (self.log)(&format!("op=yolo outcome={kind}:{done} detail={why}")),
                Err(err) => (self.log)(&format!("op=yolo outcome={kind}:{failed} detail={why}; {err}")),
            }
        }
        changed
    }

    /// The file a new rule is written to before it replaces the rule: in the
    /// same directory, with a `.` in its name so sudo never reads it.
    pub(super) fn candidate_path(&self) -> Option<PathBuf> {
        let name = self.path.file_name()?.to_str()?;
        Some(self.path.with_file_name(format!("{name}.new")))
    }

    fn replace_with(&self, rule: &str) -> Result<(), String> {
        let candidate = self
            .candidate_path()
            .ok_or_else(|| format!("the rule's path {} names no file", self.path.display()))?;
        let _ = fs::remove_file(&candidate);
        let placed = self
            .write_candidate(&candidate, rule)
            .map_err(|err| format!("could not write the rule: {err}"))
            .and_then(|()| (self.check)(&candidate))
            .and_then(|()| {
                fs::rename(&candidate, &self.path).map_err(|err| format!("could not put the rule in place: {err}"))
            });
        if placed.is_err() {
            let _ = fs::remove_file(&candidate);
        }
        placed?;
        (self.sync_dir)(self.dir()).map_err(|err| format!("could not sync the rule's directory: {err}"))
    }

    fn write_candidate(&self, candidate: &Path, rule: &str) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(candidate)?;
        file.write_all(rule.as_bytes())?;
        std::os::unix::fs::fchown(&file, Some(self.owner.0), Some(self.owner.1))?;
        file.set_permissions(Permissions::from_mode(RULE_MODE))?;
        file.sync_all()
    }
}
