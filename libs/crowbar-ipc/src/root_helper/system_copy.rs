// SPDX-License-Identifier: MIT
//! Changes from a system copy, as `system-copy apply` brings them to the real
//! system and `system-copy undo` takes them back.
//!
//! A request carries both sides of every file whole. The rules here say which
//! files may be named at all. `crowbar-actions` reads them to say what a copy
//! holds that could be applied, and the root helper holds every request to
//! them again, whoever sent it.

use super::unseen::misleads;
use serde::{Deserialize, Serialize};

pub fn is_valid_system_copy(id: &str) -> bool {
    id.strip_prefix("c-")
        .is_some_and(|letters| letters.len() == 8 && letters.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Most files one act changes.
pub const MAX_APPLIED_FILES: usize = 16;

/// Most bytes in one side of a file.
pub const MAX_APPLIED_TEXT: usize = 32 << 10;

/// Most bytes in both sides of every file of one act, so that a request
/// always fits [`super::MAX_REQUEST_FRAME`].
pub const MAX_APPLIED_BYTES: usize = 112 << 10;

/// Longest path, in bytes.
pub const MAX_APPLIED_PATH: usize = 256;

/// One side of a file's change: its permissions as four octal digits, and
/// all its text. It belongs to root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyFile {
    pub mode: String,
    pub text: String,
}

/// A change to one file: what it must be now, and what it becomes. Either is
/// left out when there is no file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyEdit {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<SystemCopyFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<SystemCopyFile>,
}

/// Why a file may not be changed from a system copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppliedFileRule {
    OutsideEtc,
    Protected,
    Name,
    Owner,
    Names,
    Attributes,
    Mode,
    Large,
    NotText,
    Unseen,
}

impl AppliedFileRule {
    /// The rule in words.
    pub const fn text(self) -> &'static str {
        match self {
            Self::OutsideEtc => {
                "Only files under /etc can be applied. Use the software actions to install or remove software."
            }
            Self::Protected => {
                "Files for accounts, sign-in, SSH and startup, files root or the desktop runs or loads, and CrowbarOS's own files cannot be changed from a copy."
            }
            Self::Name => {
                "Its path is longer than 256 bytes, has a . or .. in it, or has characters that cannot be shown."
            }
            Self::Owner => "The system's file belongs to another account or group than root.",
            Self::Names => "The system's file has more than one name.",
            Self::Attributes => "It has an access list or attributes, which cannot be applied.",
            Self::Mode => {
                "Its permissions cannot be applied. Everyone must be able to read the file and only root to write it."
            }
            Self::Large => "It is larger than 32 KiB.",
            Self::NotText => "It is not plain text.",
            Self::Unseen => "It has invisible characters or unusual spaces.",
        }
    }
}

/// What stands first below `/etc` or `/etc/xdg` in a file that must not be changed, whole or
/// up to its first dot. These are the ones known in what Base ships and in some
/// common software. Such a list cannot be complete.
const PROTECTED: &[&str] = &[
    "NetworkManager",
    "OpenCL",
    "acpi",
    "anacrontab",
    "bash",
    "bash_completion",
    "ca-certificates",
    "cron",
    "crontab",
    "crypttab",
    "cups",
    "dbus-1",
    "default",
    "depmod",
    "dhcpcd",
    "dinit",
    "dkms",
    "doas",
    "dracut",
    "e2scrub",
    "egl",
    "elogind",
    "environment",
    "fish",
    "fstab",
    "fuse",
    "gdb",
    "gitconfig",
    "glvnd",
    "gnupg",
    "group",
    "grub",
    "gshadow",
    "gss",
    "hosts.equiv",
    "init",
    "inittab",
    "inputrc",
    "kernel",
    "krb5",
    "ld",
    "ldap",
    "libva",
    "locale",
    "login",
    "logrotate",
    "lvm",
    "mdadm",
    "modprobe",
    "modules",
    "modules-load",
    "multipath",
    "nologin",
    "nss",
    "nsswitch",
    "openssl",
    "openvpn",
    "pam",
    "passwd",
    "perfconfig",
    "pipewire",
    "pkcs11",
    "pki",
    "polkit-1",
    "popt",
    "ppp",
    "profile",
    "rc",
    "resolvconf",
    "rsyncd",
    "rsyslog",
    "runit",
    "sasl",
    "sasl2",
    "securetty",
    "security",
    "shadow",
    "shadow-maint",
    "shells",
    "shosts",
    "skel",
    "slsh",
    "smartd",
    "ssh",
    "ssl",
    "subgid",
    "subuid",
    "sudo",
    "sudoers",
    "sv",
    "sysconfig",
    "sysctl",
    "sysless",
    "syslesskey",
    "systemd",
    "topdefaultrc",
    "toprc",
    "udev",
    "ufw",
    "vconsole",
    "vi",
    "vulkan",
    "vulkansc",
    "wgetrc",
    "wireguard",
    "xbps",
    "xkb",
    "zfs",
    "zprofile",
    "zsh",
    "zshenv",
    "zshrc",
    "zzz",
];

fn is_protected(below_etc: &str) -> bool {
    let settings = below_etc.strip_prefix("xdg/").unwrap_or(below_etc);
    let first = settings.split('/').next().unwrap_or_default();
    let name = first.split_once('.').map_or(first, |(name, _)| name);
    PROTECTED.contains(&name.trim_end_matches('-'))
        || PROTECTED.contains(&first)
        || first.ends_with("-hook")
        || below_etc.to_lowercase().contains("crowbar")
}

/// Whether the file at `path` may be changed: an absolute path below `/etc`
/// with nothing in it to resolve and no character that [`misleads`], and none
/// of the files that are protected.
pub fn applied_path(path: &str) -> Result<(), AppliedFileRule> {
    let below = path.strip_prefix("/etc/").ok_or(AppliedFileRule::OutsideEtc)?;
    if is_protected(below) {
        return Err(AppliedFileRule::Protected);
    }
    let named = |part: &str| !matches!(part, "" | "." | "..");
    if path.len() > MAX_APPLIED_PATH || path.contains(misleads) || !below.split('/').all(named) {
        return Err(AppliedFileRule::Name);
    }
    Ok(())
}

/// Whether a file of the user and group `owner`, with `names` names, may be
/// changed on a system whose files belong to `root`.
pub fn applied_owner(owner: (u32, u32), root: (u32, u32), names: u64) -> Result<(), AppliedFileRule> {
    if owner != root {
        Err(AppliedFileRule::Owner)
    } else if names > 1 {
        Err(AppliedFileRule::Names)
    } else {
        Ok(())
    }
}

/// Whether a file with the extended attributes `names`, each ended by a NUL,
/// may be changed. An access list is one of them. Btrfs shows a file's own
/// settings as attributes too, and those do not count.
pub fn applied_attributes(names: &[u8]) -> Result<(), AppliedFileRule> {
    if names
        .split(|byte| *byte == 0)
        .all(|name| name.is_empty() || name.starts_with(b"btrfs."))
    {
        Ok(())
    } else {
        Err(AppliedFileRule::Attributes)
    }
}

/// Whether a file may have the permissions `mode`: everyone reads it, root
/// alone writes it, and it is neither set-user-ID, set-group-ID nor sticky.
pub fn applied_mode(mode: u32) -> Result<(), AppliedFileRule> {
    if mode & !0o755 == 0 && mode & 0o444 == 0o444 {
        Ok(())
    } else {
        Err(AppliedFileRule::Mode)
    }
}

/// Whether a file may hold `text`: no more than [`MAX_APPLIED_TEXT`] bytes,
/// no control character but a line break and a tab, and none that
/// [`misleads`]. A letter of a script written from right to left is text.
pub fn applied_text(text: &str) -> Result<(), AppliedFileRule> {
    if text.len() > MAX_APPLIED_TEXT {
        return Err(AppliedFileRule::Large);
    }
    let other = |c: &char| !matches!(c, '\n' | '\t');
    if text.chars().filter(other).any(char::is_control) {
        Err(AppliedFileRule::NotText)
    } else if text.chars().filter(other).any(misleads) {
        Err(AppliedFileRule::Unseen)
    } else {
        Ok(())
    }
}

/// Whether `record` can name what an act changed: `a-` and 8 lowercase
/// letters or digits, so it never names a path.
pub fn is_valid_applied_record(record: &str) -> bool {
    record
        .strip_prefix("a-")
        .is_some_and(|rest| rest.len() == 8 && rest.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

/// Answer after `system-copy apply` or `system-copy undo` changed every file
/// it named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedChanges {
    /// The record that `system-copy undo` takes.
    pub record: String,
    pub changed: Vec<String>,
    /// Files an undo left alone, since something else changed them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<String>,
}

/// What became of one file of a recorded act.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppliedFileState {
    /// The act has not come to it yet.
    Waiting,
    Applied,
    NotApplied,
    Undone,
    /// It is neither what the act found nor what the act made.
    ChangedSince,
}

/// What became of a recorded act as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppliedState {
    /// The act is under way.
    Applying,
    Applied,
    /// Some of its files were changed and others were not.
    Partial,
    NotApplied,
    Undone,
}

impl AppliedState {
    /// The state of an act whose files are in `files`.
    pub fn of(files: impl Iterator<Item = AppliedFileState>) -> Self {
        let (mut every, mut applied, mut undone) = (0, 0, 0);
        for file in files {
            every += 1;
            match file {
                AppliedFileState::Waiting => return Self::Applying,
                AppliedFileState::Applied => applied += 1,
                AppliedFileState::Undone => undone += 1,
                AppliedFileState::NotApplied | AppliedFileState::ChangedSince => {}
            }
        }
        match (applied, undone) {
            (0, 0) => Self::NotApplied,
            (0, _) => Self::Undone,
            _ if applied == every => Self::Applied,
            _ => Self::Partial,
        }
    }
}

/// One file of a recorded act.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedFile {
    pub path: String,
    pub state: AppliedFileState,
}

/// One recorded act, without the text of its files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedRecord {
    pub record: String,
    /// When it was begun, in Unix seconds.
    pub created: u64,
    /// The thread that asked. The person's own has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The record it undid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undoes: Option<String>,
    pub state: AppliedState,
    pub files: Vec<AppliedFile>,
}

/// The acts the root helper keeps a record of, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedRecords {
    pub records: Vec<AppliedRecord>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::root_helper::{CallerIdentity, MAX_REQUEST_FRAME, RootAct, RootRequest};
    use proptest::prelude::*;
    use std::path::{Component, Path};

    fn any_path() -> impl Strategy<Value = String> {
        let part = prop_oneof![
            4 => "[a-z.]{0,4}",
            1 => prop::sample::select(vec![
                "..", ".", "etc", "passwd", "passwd-", "shadow.new", "sudoers.d", "CrowbarOS", "conf.d", "\u{7}", "\u{202e}",
            ]).prop_map(str::to_owned),
        ];
        (
            prop::sample::select(vec!["/etc/", "/etc", "etc/", "/", "//etc/", "/etc//", "/usr/"]),
            prop::collection::vec(part, 0..5),
        )
            .prop_map(|(start, parts)| format!("{start}{}", parts.join("/")))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4096))]
        #[test]
        fn no_path_that_may_be_changed_leaves_etc_or_needs_resolving(path in prop_oneof![any_path(), any::<String>()]) {
            if applied_path(&path).is_ok() {
                let parts: Vec<Component> = Path::new(&path).components().collect();
                prop_assert!(parts.len() > 2, "{path:?}");
                prop_assert_eq!(&parts[..2], &[Component::RootDir, Component::Normal("etc".as_ref())]);
                prop_assert!(parts[2..].iter().all(|part| matches!(part, Component::Normal(_))), "{path:?}");
                let whole: std::path::PathBuf = parts.iter().collect();
                prop_assert_eq!(whole.to_str(), Some(path.as_str()));
                prop_assert!(!path.contains(misleads));
                prop_assert!(!path.to_lowercase().contains("crowbar"));
                let first = parts[2].as_os_str().to_str().unwrap();
                let kept_aside = |name: &str| {
                    first.strip_prefix(name).is_some_and(|rest| {
                        let rest = rest.trim_start_matches('-');
                        rest.is_empty() || rest.starts_with('.')
                    })
                };
                prop_assert!(!PROTECTED.iter().any(|name| kept_aside(name)), "{path:?}");
            }
        }

        #[test]
        fn what_misleads_is_refused_in_a_name_and_in_text(before in "[a-z]{0,3}", c in any::<char>(), after in "[a-z]{1,3}") {
            let named = applied_path(&format!("/etc/x{before}{c}{after}"));
            prop_assert_eq!(named == Err(AppliedFileRule::Name), misleads(c));
            let expected = match c {
                '\n' | '\t' => Ok(()),
                c if c.is_control() => Err(AppliedFileRule::NotText),
                c if misleads(c) => Err(AppliedFileRule::Unseen),
                _ => Ok(()),
            };
            prop_assert_eq!(applied_text(&format!("{before}{c}{after}")), expected);
        }

        #[test]
        fn a_mode_that_may_be_applied_lets_everyone_read_and_root_alone_write(mode in 0_u32..0o200_000) {
            let good = mode < 0o1000 && mode & 0o444 == 0o444 && mode & 0o022 == 0;
            prop_assert_eq!(applied_mode(mode).is_ok(), good);
        }

        #[test]
        fn an_acts_state_is_that_of_its_files(files in prop::collection::vec(prop::sample::select(vec![
            AppliedFileState::Waiting, AppliedFileState::Applied, AppliedFileState::NotApplied,
            AppliedFileState::Undone, AppliedFileState::ChangedSince,
        ]), 1..6)) {
            use AppliedFileState::{Applied, Undone, Waiting};
            let state = AppliedState::of(files.iter().copied());
            prop_assert_eq!(state == AppliedState::Applying, files.contains(&Waiting));
            if !files.contains(&Waiting) {
                prop_assert_eq!(state == AppliedState::Applied, files.iter().all(|file| *file == Applied));
                prop_assert_eq!(
                    matches!(state, AppliedState::Applied | AppliedState::Partial),
                    files.contains(&Applied)
                );
                prop_assert_eq!(state == AppliedState::Undone, !files.contains(&Applied) && files.contains(&Undone));
            }
        }
    }

    #[test]
    fn files_that_could_give_root_or_stop_a_start_are_protected_and_settings_are_not() {
        for protected in [
            "passwd",
            "passwd-",
            "shadow",
            "group.lock",
            "gshadow-",
            "subuid",
            "sudoers",
            "sudoers.d/extra",
            "sudoers.dist",
            "pam.d/login",
            "ssh/sshd_config",
            "ld.so.preload",
            "runit/1",
            "sv/sshd/run",
            "sv/crowbar-lever/run",
            "rc.local",
            "rc.shutdown",
            "rc.conf",
            "fstab",
            "crypttab",
            "doas.conf",
            "profile",
            "profile.d/mine.sh",
            "environment",
            "bash/bashrc.d/mine.sh",
            "crontab",
            "cups/cups-files.conf",
            "cron.d/mine",
            "cron.daily/mine",
            "modprobe.d/mine.conf",
            "modules-load.d/mine.conf",
            "udev/rules.d/90-mine.rules",
            "dracut.conf",
            "dracut.conf.d/mine.conf",
            "default/grub",
            "grub.d/40_custom",
            "kernel.d/post-install/50-mine",
            "sysctl.conf",
            "sysctl.d/90-mine.conf",
            "ld.so.conf",
            "ld.so.conf.d/mine.conf",
            "nsswitch.conf",
            "resolvconf.conf",
            "rsyncd.conf",
            "dhcpcd.enter-hook",
            "dhcpcd.conf",
            "bash_completion.d/mine",
            "fuse.conf",
            "gdb/gdbinit",
            "gitconfig",
            "inputrc",
            "locale.conf",
            "nologin",
            "vi.exrc",
            "syslesskey",
            "popt",
            "popt.d/mine",
            "toprc",
            "topdefaultrc",
            "gnupg/gpg.conf",
            "krb5.conf",
            "sasl2/mine.conf",
            "perfconfig",
            "pipewire/client.conf",
            "shadow-maint/useradd-post.d/mine",
            "sysconfig/dkms",
            "vconsole.conf",
            "hosts.equiv",
            "egl/egl_external_platform.d/mine.json",
            "glvnd/egl_vendor.d/mine.json",
            "vulkan/icd.d/mine.json",
            "xdg/vulkan/implicit_layer.d/mine.json",
            "xkb/symbols/us",
            "skel/.bashrc",
            "slsh.rc",
            "wgetrc",
            "zzz.d/resume/mine",
            "sysctl.d/30-crowbaros.conf",
            "zzz.d/suspend/50-crowbar-lock",
            "CrowbarOS/x",
        ] {
            let path = format!("/etc/{protected}");
            assert_eq!(applied_path(&path), Err(AppliedFileRule::Protected), "{path}");
        }
        for open in [
            "motd",
            "hosts",
            "hostname",
            "resolv.conf",
            "chrony.conf",
            "iwd/main.conf",
            "fonts/local.conf",
            "xdg/user-dirs.conf",
            "groups",
            "conf.d/a b",
        ] {
            assert_eq!(applied_path(&format!("/etc/{open}")), Ok(()), "{open}");
        }
        assert_eq!(applied_path("/etc"), Err(AppliedFileRule::OutsideEtc));
        assert_eq!(applied_path("/etc/../usr/x"), Err(AppliedFileRule::Name));
        let long = |bytes: usize| format!("/etc/{}", "a".repeat(bytes - "/etc/".len()));
        assert_eq!(applied_path(&long(MAX_APPLIED_PATH)), Ok(()));
        assert_eq!(applied_path(&long(MAX_APPLIED_PATH + 1)), Err(AppliedFileRule::Name));
        assert!(AppliedFileRule::Name.text().contains(&MAX_APPLIED_PATH.to_string()));
    }

    #[test]
    fn a_file_belongs_to_root_alone_has_one_name_and_no_attributes_but_btrfs_own() {
        let root = (0, 0);
        assert_eq!(applied_owner(root, root, 1), Ok(()));
        for owner in [(1003, 0), (0, 1003), (1003, 1003)] {
            assert_eq!(applied_owner(owner, root, 1), Err(AppliedFileRule::Owner));
        }
        assert_eq!(applied_owner(root, root, 2), Err(AppliedFileRule::Names));
        for names in [&b""[..], b"btrfs.compression\0"] {
            assert_eq!(applied_attributes(names), Ok(()));
        }
        for names in [
            &b"user.note\0"[..],
            b"system.posix_acl_access\0",
            b"btrfs.compression\0security.capability\0",
        ] {
            assert_eq!(applied_attributes(names), Err(AppliedFileRule::Attributes));
        }
    }

    #[test]
    fn plain_text_whose_every_character_can_be_seen_is_what_may_be_applied() {
        for text in [
            "",
            "a\tb\nc",
            "caf\u{e9} \u{65e5}\u{672c} \u{1f600} \u{2014}",
            "# \u{5d0} yes \u{627}",
        ] {
            assert_eq!(applied_text(text), Ok(()), "{text:?}");
        }
        for text in ["a\r\n", "\0", "\u{1b}[31m", "\u{7f}", "\u{85}"] {
            assert_eq!(applied_text(text), Err(AppliedFileRule::NotText), "{text:?}");
        }
        assert_eq!(applied_text(&"a".repeat(MAX_APPLIED_TEXT)), Ok(()));
        assert_eq!(
            applied_text(&"a".repeat(MAX_APPLIED_TEXT + 1)),
            Err(AppliedFileRule::Large)
        );
    }

    #[test]
    fn a_record_never_names_a_path() {
        assert!(is_valid_applied_record("a-0123abcz"));
        for record in [
            "",
            "a-",
            "a-0123abc",
            "a-0123ABCZ",
            "a-../../x",
            "c-0123abcz",
            "a-0123abcz\n",
        ] {
            assert!(!is_valid_applied_record(record), "{record:?}");
        }
    }

    #[test]
    fn the_largest_act_fits_a_request() {
        let longest = |number: usize| format!("/etc/{number:02}{}", "\"".repeat(MAX_APPLIED_PATH - 7));
        let edits: Vec<SystemCopyEdit> = (0..MAX_APPLIED_FILES)
            .map(|number| {
                let file = || SystemCopyFile {
                    mode: "0644".into(),
                    text: "\n".repeat(MAX_APPLIED_BYTES / MAX_APPLIED_FILES / 2),
                };
                SystemCopyEdit {
                    path: longest(number),
                    before: Some(file()),
                    after: Some(file()),
                }
            })
            .collect();
        assert!(edits.iter().all(|edit| applied_path(&edit.path).is_ok()));
        let request = RootRequest::Act {
            act: RootAct::system_copy_apply(&edits),
            thread_id: Some("t".repeat(255)),
        };
        let bytes = serde_json::to_vec(&request).unwrap().len();
        assert!(bytes < MAX_REQUEST_FRAME, "{bytes}");
        const { assert!(MAX_APPLIED_TEXT * 2 <= MAX_APPLIED_BYTES) };
    }

    #[test]
    fn records_and_answers_are_written_as_the_root_helper_sends_them() {
        let applied = AppliedChanges {
            record: "a-0123abcz".into(),
            changed: vec!["/etc/motd".into()],
            left: Vec::new(),
        };
        let written = r#"{"record":"a-0123abcz","changed":["/etc/motd"]}"#;
        assert_eq!(serde_json::to_string(&applied).unwrap(), written);
        assert_eq!(serde_json::from_str::<AppliedChanges>(written).unwrap(), applied);
        let records = AppliedRecords {
            records: vec![AppliedRecord {
                record: "a-0123abcz".into(),
                created: 1_765_300_000,
                thread: Some("t-0123456789ab".into()),
                undoes: None,
                state: AppliedState::Partial,
                files: vec![
                    AppliedFile {
                        path: "/etc/motd".into(),
                        state: AppliedFileState::Applied,
                    },
                    AppliedFile {
                        path: "/etc/issue".into(),
                        state: AppliedFileState::NotApplied,
                    },
                ],
            }],
        };
        let written = concat!(
            r#"{"records":[{"record":"a-0123abcz","created":1765300000,"thread":"t-0123456789ab","state":"partial","#,
            r#""files":[{"path":"/etc/motd","state":"applied"},{"path":"/etc/issue","state":"not_applied"}]}]}"#,
        );
        assert_eq!(serde_json::to_string(&records).unwrap(), written);
        assert_eq!(serde_json::from_str::<AppliedRecords>(written).unwrap(), records);
        assert_eq!(CallerIdentity::Person.thread(), None);
    }
}
