// SPDX-License-Identifier: MIT
//! What a crate's sources may hold: `unsafe` code in the files named for
//! it, and names, words, and code that have one owner.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use crate::{
    programs::{Programs, program_of, program_starts},
    source::{SourceFile, Token, code_tokens, read_code, read_rust_sources},
};

/// Every file of both workspaces' crates that holds `unsafe` code outside
/// tests, and why each must: a file under a crate's `src`, or the build
/// script at its root, which Cargo compiles too. No other file may hold
/// any, and an entry that holds none now must leave the list. An entry that names a directory
/// stands for the files inside it: `fulcrum-sys` alone has one, since the
/// bindings are all that crate is.
const UNSAFE_FILES: &[(&str, &str)] = &[
    (
        "apps/viewer/src/child.rs",
        "the limits on a program that reads an untrusted PDF, picture or media file are set in that child before it runs, which only `pre_exec` can do",
    ),
    (
        "apps/viewer/src/mpv_ffi.rs",
        "Viewer loads libmpv on demand and calls its C client and software renderer on one owning thread",
    ),
    (
        "base/helpers/src/crypt.rs",
        "a password is hashed by libcrypt's reentrant calls, C functions that work in buffers of ours",
    ),
    (
        "base/helpers/src/sys.rs",
        "a command takes its account in its child before it runs, which only `pre_exec` can do, a descriptor is kept across exec, a process is held and waited on by a descriptor, init and a process group are sent signals, a file says which mount it is on, a file system says what room it has and is written out, and two folders are swapped in one step",
    ),
    (
        "base/launcher/src/sys.rs",
        "a command drops root for the person's account, takes a session of its own, enters a control group, and is made to end with its parent, each in its child before it runs",
    ),
    (
        "base/person/src/account.rs",
        "an account is looked up in the password database with libc's reentrant calls, and its groups and IDs are taken with `setgroups`, `setresgid`, and `setresuid`",
    ),
    (
        "base/recorder/src/gpu",
        "the recorder loads GBM, EGL, GLES, CUDA and NVENC when a recording first needs each, and this module keeps each behind a safe interface",
    ),
    (
        "compositor/sys/src",
        "Fulcrum's bindings to DRM, GBM, EGL and GLES, libinput, xkbcommon, and the kernel's buffers and sync objects are kept in this one crate, each behind a safe interface",
    ),
    (
        "lever/client/src/sys.rs",
        "the client waits on several descriptors with `poll` and hears Ctrl-C through a handler installed with `sigaction`",
    ),
    (
        "lever/src/sys/fds.rs",
        "descriptors are polled, made non-blocking, and given a mode by their numbers, and random bytes are asked of the kernel",
    ),
    (
        "lever/src/sys/process.rs",
        "Lever limits its own glibc allocator arenas, adopts and reaps orphaned processes, watches processes through pidfds and the kernel's process events, and signals them",
    ),
    (
        "lever/src/sys/signals.rs",
        "the handlers that tell Lever to stop and that a child has ended are installed with `sigaction` and write to a pipe",
    ),
    (
        "lever/src/sys/spawn.rs",
        "a child is put in its process group and cgroup before it runs, which only `pre_exec` can do, and its group is sent signals",
    ),
    (
        "libs/crowbar-actions/cli/src/terminal.rs",
        "the signal handlers that put the terminal back when the person stops a command are installed with `sigaction`",
    ),
    (
        "libs/crowbar-fs/src/inotify.rs",
        "the one inotify wrapper reads the kernel's event records from a byte buffer",
    ),
    (
        "libs/crowbar-ipc/src/frames/stream.rs",
        "a connection is made without blocking and waited for with `poll`",
    ),
    (
        "libs/crowbar-ipc/src/peer.rs",
        "who is at the other end of a socket is asked of the kernel",
    ),
    (
        "libs/crowbar-ipc/src/secret.rs",
        "the person's password is zeroed with writes the compiler may not leave out",
    ),
    (
        "libs/crowbar-ipc/src/shell_control.rs",
        "the control channel the shell is handed is adopted by its descriptor's number",
    ),
    (
        "libs/crowbar-vendor-apps/src/sys.rs",
        "a recipe's step is set up in its child before it runs, and stopped with the signals the person sends",
    ),
];

/// The files and folders the person's settings and what the system ships are
/// kept in, and the place of a program the system runs, each with the one
/// crate that names it. Every other crate takes the name from that crate,
/// so each has one definition of where it is. A name is spelled wherever a
/// string holds it as whole path segments: at the string's start or after a
/// `/`, and at its end or before a `/`.
const SETTINGS_FILE_OWNERS: &[(&str, &str)] = &[
    ("active.json", "libs/crowbar-theme"),
    ("appearance.lock", "libs/crowbar-theme"),
    ("library.json", "libs/crowbar-theme"),
    ("input.json", "libs/crowbar-actions"),
    ("spelling.json", "libs/crowbar-actions"),
    ("spelling.lock", "libs/crowbar-actions"),
    ("time-format.json", "libs/crowbar-protocol"),
    ("time-format.lock", "libs/crowbar-actions"),
    ("power.json", "libs/crowbar-actions"),
    ("windows.json", "libs/crowbar-actions"),
    ("zone-suggestions.json", "libs/crowbar-actions"),
    ("windows.lock", "libs/crowbar-actions"),
    ("drawer.json", "libs/crowbar-protocol"),
    ("lever.json", "libs/crowbar-protocol"),
    ("transfer.json", "libs/crowbar-transfer"),
    ("dock.json", "base/launcher"),
    ("launcher.json", "base/launcher"),
    ("files.json", "apps/files"),
    (".config/crowbaros", "libs/crowbar-fs"),
    ("/usr/share/crowbaros/themes", "libs/crowbar-theme"),
    ("/usr/share/crowbaros-shell", "libs/crowbar-theme"),
    ("/usr/share/crowbaros/recipes", "libs/crowbar-actions"),
    ("/usr/share/crowbaros/void-apps", "libs/crowbar-actions"),
    ("/usr/share/crowbaros/spelling", "libs/crowbar-spelling"),
    ("/usr/share/crowbaros/system-files", "libs/crowbar-ipc"),
    ("/usr/local/bin/opencode", "libs/crowbar-protocol"),
];

/// Names in the environment that carry a meaning between programs, each
/// with the one crate that names it. A name is spelled wherever a string
/// holds it as a whole word, with no letter, digit, or `_` on either side.
const ENVIRONMENT_NAME_OWNERS: &[(&str, &str)] = &[
    ("CLAUDE_CONFIG_DIR", "libs/crowbar-protocol"),
    ("OPENCODE_CONFIG_DIR", "libs/crowbar-protocol"),
];

/// Words that carry a meaning between programs, each with the one crate
/// that writes and reads them. Text that holds such words anywhere else,
/// outside tests, is a second definition of what they mean.
const PHRASE_OWNERS: &[(&str, &str)] = &[
    ("at Fulcrum's ask", "libs/crowbar-ipc"),
    ("mcp__crowbar__", "libs/crowbar-protocol"),
];

/// Strings outside an owner's crate that still spell a name of
/// [`SETTINGS_FILE_OWNERS`] or [`ENVIRONMENT_NAME_OWNERS`], or words of
/// [`PHRASE_OWNERS`], each as its file and the string as the source has it.
/// No other string may, and an entry its file no longer holds must leave the
/// list, so it can only shrink.
const STILL_SPELLED: &[(&str, &str)] = &[];

/// An outside program, folder, or bus name with who may spell it in strings
/// and who may start it as a program, outside tests.
#[derive(Clone, Copy)]
struct OutsideInterface {
    name: &'static str,
    /// Crates that alone may spell `name` as a whole word in any string, or
    /// empty when spelling is not held to an owner.
    spelled_by: &'static [&'static str],
    /// Crates that start `name` by a string or constant, as [`crate::programs`]
    /// reads starts, or empty when no crate does.
    started_by: &'static [&'static str],
}

/// Programs, folders, and bus names from outside a crate that the system
/// drives, each with the crates that alone may spell it (`spelled_by`) and the
/// crates that start it (`started_by`), outside tests. Every other crate asks
/// one of those to do the work, or takes the name from a spelling owner, so
/// what is known of each outside interface is kept in one place. Every program
/// a crate of the root workspace starts by a string or constant has a row
/// naming the starter in `started_by`, or is in [`PROGRAMS_ANYONE_RUNS`], and
/// a `started_by` crate that no longer starts its program must leave. The few
/// strings elsewhere that must spell a name are in [`OUTSIDE_NAMES_KEPT`], and
/// the ones on their way to an owner in [`OUTSIDE_NAMES_STILL_SPELLED`].
const OUTSIDE_INTERFACE_OWNERS: &[OutsideInterface] = &[
    OutsideInterface {
        name: "fjord",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &["base/launcher"],
    },
    OutsideInterface {
        name: "tailscale",
        spelled_by: &["lever/remote", "libs/crowbar-actions", "apps/software"],
        started_by: &["lever/remote"],
    },
    OutsideInterface {
        name: "git",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "crowbaros-viewer",
        spelled_by: &["libs/crowbar-protocol"],
        started_by: &["libs/crowbar-actions", "base/launcher", "lever"],
    },
    OutsideInterface {
        name: "crowbaros-files",
        spelled_by: &[],
        started_by: &["base/portal"],
    },
    OutsideInterface {
        name: "xbps-query",
        spelled_by: &["libs/crowbar-actions", "base/helpers"],
        started_by: &["base/helpers", "libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "xbps-install",
        spelled_by: &["libs/crowbar-actions", "base/helpers"],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "xbps-remove",
        spelled_by: &["libs/crowbar-actions", "base/helpers"],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "xbps-pkgdb",
        spelled_by: &["libs/crowbar-actions", "base/helpers"],
        started_by: &[],
    },
    OutsideInterface {
        name: "vkpurge",
        spelled_by: &["base/helpers"],
        started_by: &[],
    },
    OutsideInterface {
        name: "/var/db/xbps",
        spelled_by: &["libs/crowbar-actions", "base/helpers"],
        started_by: &[],
    },
    OutsideInterface {
        name: "visudo",
        spelled_by: &["base/helpers"],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "wpctl",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &["libs/crowbar-actions", "base/launcher"],
    },
    OutsideInterface {
        name: "pw-mon",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &["apps/studio-settings"],
    },
    OutsideInterface {
        name: "gsettings",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &["base/launcher"],
    },
    OutsideInterface {
        name: "net.connman.iwd",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &[],
    },
    OutsideInterface {
        name: "org.bluez",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &[],
    },
    OutsideInterface {
        name: "/usr/bin/gnome-keyring-daemon",
        spelled_by: &["base/helpers"],
        started_by: &[],
    },
    OutsideInterface {
        name: "/usr/bin/poweroff",
        spelled_by: &["libs/crowbar-ipc"],
        started_by: &[],
    },
    OutsideInterface {
        name: "/usr/bin/reboot",
        spelled_by: &["libs/crowbar-ipc"],
        started_by: &[],
    },
    OutsideInterface {
        name: "/usr/bin/sv",
        spelled_by: &["base/helpers"],
        started_by: &[],
    },
    OutsideInterface {
        name: "svlogd",
        spelled_by: &["base/helpers"],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "/usr/bin/zzz",
        spelled_by: &["libs/crowbar-ipc"],
        started_by: &[],
    },
    OutsideInterface {
        name: "org.a11y.Bus",
        spelled_by: &["libs/crowbar-protocol"],
        started_by: &[],
    },
    OutsideInterface {
        name: "at-spi-bus-launcher",
        spelled_by: &[],
        started_by: &["base/launcher"],
    },
    OutsideInterface {
        name: "btrfs",
        spelled_by: &[],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "bwrap",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "chronyc",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "claude",
        spelled_by: &[],
        started_by: &["lever/client"],
    },
    OutsideInterface {
        name: "crowbar-launcher",
        spelled_by: &[],
        started_by: &["base/launcher"],
    },
    OutsideInterface {
        name: "crowbar",
        spelled_by: &[],
        started_by: &["base/vendor-updates", "libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "crowbaros-shell",
        spelled_by: &[],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "curl",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "dbus-daemon",
        spelled_by: &[],
        started_by: &["base/launcher"],
    },
    OutsideInterface {
        name: "dbus-send",
        spelled_by: &[],
        started_by: &["base/launcher"],
    },
    OutsideInterface {
        name: "dd",
        spelled_by: &[],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "df",
        spelled_by: &[],
        started_by: &["apps/studio-settings"],
    },
    OutsideInterface {
        name: "djxl",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "ffmpeg",
        spelled_by: &["base/recorder", "libs/crowbar-actions"],
        started_by: &["apps/viewer", "base/recorder"],
    },
    OutsideInterface {
        name: "pw-dump",
        spelled_by: &[],
        started_by: &["base/recorder"],
    },
    OutsideInterface {
        name: "pw-metadata",
        spelled_by: &[],
        started_by: &["base/recorder"],
    },
    OutsideInterface {
        name: "pw-record",
        spelled_by: &["base/recorder"],
        started_by: &[],
    },
    OutsideInterface {
        name: "setpriv",
        spelled_by: &[],
        started_by: &["base/recorder"],
    },
    OutsideInterface {
        name: "ffprobe",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "vips",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "vipsheader",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "heif-convert",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "heif-dec",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "findmnt",
        spelled_by: &[],
        started_by: &["apps/studio-settings", "base/helpers"],
    },
    OutsideInterface {
        name: "gdbus",
        spelled_by: &[],
        started_by: &["base/launcher"],
    },
    OutsideInterface {
        name: "gio",
        spelled_by: &[],
        started_by: &["apps/lever-settings", "base/launcher"],
    },
    OutsideInterface {
        name: "groupadd",
        spelled_by: &[],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "groupdel",
        spelled_by: &[],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "install",
        spelled_by: &[],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "ip",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "mv",
        spelled_by: &[],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "nvidia-smi",
        spelled_by: &[],
        started_by: &["apps/monitor"],
    },
    OutsideInterface {
        name: "opencode",
        spelled_by: &[],
        started_by: &["lever/client"],
    },
    OutsideInterface {
        name: "pdfinfo",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "fc-list",
        spelled_by: &["libs/crowbar-theme"],
        started_by: &["libs/crowbar-actions", "libs/crowbar-ui"],
    },
    OutsideInterface {
        name: "fc-scan",
        spelled_by: &["libs/crowbar-theme"],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "tar",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "unzip",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "pdftocairo",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "pdftoppm",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "pdftotext",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "qpdf",
        spelled_by: &[],
        started_by: &["apps/viewer"],
    },
    OutsideInterface {
        name: "rm",
        spelled_by: &[],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "sha256sum",
        spelled_by: &[],
        started_by: &["base/helpers"],
    },
    OutsideInterface {
        name: "sh",
        spelled_by: &[],
        started_by: &["lever"],
    },
    OutsideInterface {
        name: "mimetype",
        spelled_by: &["libs/crowbar-actions"],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "xdg-mime",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "update-desktop-database",
        spelled_by: &["libs/crowbar-vendor-apps"],
        started_by: &["libs/crowbar-vendor-apps"],
    },
    OutsideInterface {
        name: "chromium",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "google-chrome",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "brave-browser",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "microsoft-edge",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "vivaldi-stable",
        spelled_by: &[],
        started_by: &["libs/crowbar-actions"],
    },
    OutsideInterface {
        name: "xdg-open",
        spelled_by: &[],
        started_by: &["apps/files"],
    },
];

/// Programs that are no interface of their own, which any crate may start,
/// each with why. One that no crate starts must leave the list.
const PROGRAMS_ANYONE_RUNS: &[(&str, &str)] = &[];

/// Strings outside its owners' crates that still name something of
/// [`OUTSIDE_INTERFACE_OWNERS`] while it moves to an owner, each as its
/// file and the string as the source has it. No other string may, and an
/// entry its file no longer holds must leave the list, so it can only
/// shrink.
const OUTSIDE_NAMES_STILL_SPELLED: &[(&str, &str)] = &[];

/// The starts of a program that no string names, each as its file, the
/// function it is in, and where the name comes from: a setting, a recipe,
/// an argument, a table of the same file. [`crate::programs`] says what it
/// reads as a name. No other start may be given a name it cannot read, and
/// an entry whose function starts nothing so must leave the list.
const PROGRAMS_NAMED_AS_THEY_RUN: &[(&str, &str, &str)] = &[
    (
        "base/helpers/src/root_helper/exec.rs",
        "run_root_act_within",
        "the program of the root act it runs: one `acts.rs` names by its path, or the one an explicit command names",
    ),
    (
        "base/helpers/src/unlock.rs",
        "keyring",
        "the program `keyring.rs` asks it to start as the person, which that file names by its path",
    ),
    (
        "base/launcher/src/app.rs",
        "as_app",
        "the program the launcher is asked to start as an app",
    ),
    (
        "lever/client/src/onboarding.rs",
        "build_sign_in_command",
        "the program a harness's settings name",
    ),
    (
        "lever/src/actions.rs",
        "refresh",
        "the `crowbar` program Lever is given or finds, which `DEFAULT_CROWBAR_BIN` names where it finds none",
    ),
    (
        "lever/src/claude/mod.rs",
        "spawn_probe_transport",
        "the program a harness's settings name",
    ),
    (
        "lever/src/claude/session.rs",
        "spawn_thread_process",
        "the program a harness's settings name",
    ),
    (
        "lever/src/harness.rs",
        "command",
        "the program configured for the harness instance, for a session or a discovery and account check",
    ),
    (
        "lever/src/probe.rs",
        "probe_instance",
        "the program a harness's settings name, where it is found",
    ),
    (
        "lever/src/service/action_worker.rs",
        "spawn",
        "the `crowbar` program the request for an OS action names, which is the one Lever is given or finds",
    ),
    (
        "lever/src/shared_mcp/local.rs",
        "command",
        "the program the person configured for a shared MCP server, for a check or a harness session",
    ),
    (
        "libs/crowbar-actions/src/apps/launch.rs",
        "launch_for_thread",
        "the `gio` its `Launch` names in a field, which the file writes as a string there",
    ),
    (
        "libs/crowbar-actions/src/software/xbps.rs",
        "needs_index",
        "`xbps-query` at the path `xbps_query_path` gives: the environment's, or `DEFAULT_XBPS_QUERY`",
    ),
    (
        "libs/crowbar-actions/src/software/xbps.rs",
        "search",
        "`xbps-query` at the path `xbps_query_path` gives: the environment's, or `DEFAULT_XBPS_QUERY`",
    ),
    (
        "libs/crowbar-actions/src/software/xbps.rs",
        "show",
        "`xbps-query` at the path `xbps_query_path` gives: the environment's, or `DEFAULT_XBPS_QUERY`",
    ),
    (
        "libs/crowbar-vendor-apps/src/install/apply.rs",
        "put_in_place",
        "the app a recipe's step has just installed, asked for its version",
    ),
    (
        "libs/crowbar-vendor-apps/src/install/mod.rs",
        "reported_version",
        "the installed app a record's version command names",
    ),
    (
        "libs/crowbar-vendor-apps/src/install/mod.rs",
        "step_command",
        "the installed app that a step of its record or of its recipe names",
    ),
    (
        "libs/crowbar-vendor-apps/src/step.rs",
        "run",
        "the program a recipe's own install step names, in the release it staged",
    ),
];

/// The strings outside its owners' crates that spell a name of
/// [`OUTSIDE_INTERFACE_OWNERS`], or name a program with no row there, and
/// stay: each as its file, the string as the source has it, and why no name
/// of an owner's can stand in its place. No other string may. An entry that
/// gives no reason, or whose file no longer holds the string, fails the
/// check.
const OUTSIDE_NAMES_KEPT: &[(&str, &str, &str)] = &[
    (
        "apps/shell/src/gallery/fixtures.rs",
        "xbps-query -f restic | grep sv",
        "sample text of a command, shown in a scene of the shell's design gallery; nothing runs it",
    ),
    (
        "lever/src/credentials/definition/words/context/command.rs",
        "curl",
        "Lever recognizes the command in shared text to distinguish form fields from database passwords. It cannot link crowbar-actions and runs no command here.",
    ),
];

/// Code that some crates alone write, outside tests: the code as it is
/// spelled, the crates that write it, and what any other crate does
/// instead. It is found among a file's tokens, so a comment or a string
/// that holds its text is not it.
const CODE_OWNERS: &[(&str, &[&str], &str)] = &[(
    "ServerMessage::Reply(",
    &["libs/crowbar-protocol", "lever"],
    "Lever writes its replies and `crowbar-protocol` tells them from its events; ask `crowbar-protocol` for the reply a request waits for",
)];

/// Files outside its owners' crates that still write code of
/// [`CODE_OWNERS`], each with the code as that list spells it. No other file
/// may, and an entry whose file no longer writes it must leave the list, so
/// it can only shrink.
const STILL_WRITTEN: &[(&str, &str)] = &[];

/// Runtime paths and environment names that two crates of the root
/// workspace still spell, outside tests. Every other string that starts
/// with `/run/crowbar`, or is a name of the form `CROWBAR_…`, is spelled in
/// one crate, and the others take it from there. An entry that two crates
/// no longer spell must leave the list, so it can only shrink.
const RUNTIME_NAMES_SPELLED_TWICE: &[&str] = &[];

pub(crate) fn check_names_with_one_owner(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut files = Vec::new();
    for manifest_path in member_manifests {
        if manifest_path.starts_with(repo_root.join("compositor")) || manifest_path.starts_with(repo_root.join("xtask"))
        {
            continue;
        }
        let Some(src) = manifest_path.parent().map(|dir| dir.join("src")) else {
            continue;
        };
        if src.is_dir()
            && let Err(err) = read_rust_sources(repo_root, &src, &mut files)
        {
            errors.push(err);
        }
    }
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect();
    let files = read_code(&files);
    let mut spelled = names_spelled_outside_their_owner(&files, SETTINGS_FILE_OWNERS);
    spelled.extend(environment_names_spelled_outside_their_owner(
        &files,
        ENVIRONMENT_NAME_OWNERS,
    ));
    spelled.extend(phrases_spelled_outside_their_owner(&files, PHRASE_OWNERS));
    errors.extend(still_spelled_errors(&spelled, STILL_SPELLED));
    let spelled_whole: Vec<(&str, &[&str])> = OUTSIDE_INTERFACE_OWNERS
        .iter()
        .filter(|row| !row.spelled_by.is_empty())
        .map(|row| (row.name, row.spelled_by))
        .collect();
    let mut outside = outside_interfaces_spelled_outside_their_owners(&files, &spelled_whole);
    let code = code_owner_errors(&files, CODE_OWNERS, STILL_WRITTEN);
    let runtime = runtime_name_errors(&files, RUNTIME_NAMES_SPELLED_TWICE);
    let programs = program_starts(files);
    let (started, table_errors) = program_owner_findings(
        &programs,
        OUTSIDE_INTERFACE_OWNERS,
        PROGRAMS_ANYONE_RUNS,
        OUTSIDE_NAMES_STILL_SPELLED,
    );
    outside.extend(started);
    errors.extend(outside_name_errors(
        outside,
        OUTSIDE_NAMES_KEPT,
        OUTSIDE_NAMES_STILL_SPELLED,
    ));
    errors.extend(table_errors);
    errors.extend(unnamed_start_errors(&programs, PROGRAMS_NAMED_AS_THEY_RUN));
    errors.extend(code);
    errors.extend(runtime);
}

fn is_runtime_name(text: &str) -> bool {
    text.starts_with("/run/crowbar")
        || text.strip_prefix("CROWBAR_").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        })
}

fn runtime_name_errors(files: &[SourceFile<'_, String>], spelled_twice: &[&str]) -> Vec<String> {
    let mut spelled: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for file in files {
        if file.test_only {
            continue;
        }
        let owner = file
            .path
            .split_once("/src/")
            .map_or(file.path.as_str(), |(owner, _)| owner);
        for token in &file.code {
            if let Token::Text(text) = token
                && is_runtime_name(text)
            {
                spelled.entry(text).or_default().insert(owner);
            }
        }
    }
    let mut errors = Vec::new();
    for (name, owners) in &spelled {
        if owners.len() > 1 && !spelled_twice.contains(name) {
            let owners: Vec<String> = owners.iter().map(|owner| format!("`{owner}`")).collect();
            errors.push(format!(
                "`{name}` is spelled in {}: a runtime path or an environment name is spelled in one crate, and the others take it from there",
                owners.join(" and ")
            ));
        }
    }
    for name in spelled_twice {
        if spelled.get(*name).is_none_or(|owners| owners.len() < 2) {
            errors.push(format!(
                "RUNTIME_NAMES_SPELLED_TWICE lists `{name}`, but two crates no longer spell it: remove the entry"
            ));
        }
    }
    errors
}

/// A string outside an owner's crate that spells what the owner alone may.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Spelled {
    path: String,
    literal: String,
    error: String,
}

/// The errors for each string of `spelled` that `still` does not excuse, and
/// for each entry of `still` that excuses none.
fn still_spelled_errors(spelled: &BTreeSet<Spelled>, still: &[(&str, &str)]) -> Vec<String> {
    let excused = |found: &Spelled| still.contains(&(found.path.as_str(), found.literal.as_str()));
    let mut errors: Vec<String> = spelled
        .iter()
        .filter(|found| !excused(found))
        .map(|found| format!("{}: {}: {:?}", found.path, found.error, found.literal))
        .collect();
    for (path, literal) in still {
        if !spelled
            .iter()
            .any(|found| found.path == *path && found.literal == *literal)
        {
            errors.push(format!(
                "STILL_SPELLED lists {literal:?} in `{path}`, but the file no longer spells a name or words with one owner there: remove the entry"
            ));
        }
    }
    errors
}

/// The errors for each string of `spelled` that no entry of `kept` names,
/// and for each entry of `kept` that gives no reason or names a string its
/// file no longer holds.
fn kept_outside_name_errors(spelled: &BTreeSet<Spelled>, kept: &[(&str, &str, &str)]) -> Vec<String> {
    let mut errors: Vec<String> = spelled
        .iter()
        .filter(|found| {
            !kept
                .iter()
                .any(|(path, literal, _)| found.path == *path && found.literal == *literal)
        })
        .map(|found| format!("{}: {}: {:?}", found.path, found.error, found.literal))
        .collect();
    for (path, literal, reason) in kept {
        if reason.trim().is_empty() {
            errors.push(format!(
                "OUTSIDE_NAMES_KEPT lists {literal:?} in `{path}` with no reason: say why no name of an owner's can stand there"
            ));
        }
        if !spelled
            .iter()
            .any(|found| found.path == *path && found.literal == *literal)
        {
            errors.push(format!(
                "OUTSIDE_NAMES_KEPT lists {literal:?} in `{path}`, kept because \"{reason}\", but the file no longer spells an outside interface there: remove the entry"
            ));
        }
    }
    errors
}

/// The errors [`kept_outside_name_errors`] gives for the strings of
/// `spelled` that `still` does not excuse, and for each entry of `still`
/// that excuses none.
fn outside_name_errors(
    mut spelled: BTreeSet<Spelled>,
    kept: &[(&str, &str, &str)],
    still: &[(&str, &str)],
) -> Vec<String> {
    let mut gone = Vec::new();
    for (path, literal) in still {
        let before = spelled.len();
        spelled.retain(|found| found.path != *path || found.literal != *literal);
        if spelled.len() == before {
            gone.push(format!(
                "OUTSIDE_NAMES_STILL_SPELLED lists {literal:?} in `{path}`, but the file no longer names an outside interface there: remove the entry"
            ));
        }
    }
    let mut errors = kept_outside_name_errors(&spelled, kept);
    errors.extend(gone);
    errors
}

/// The crate a file is part of: its path up to `/src/`.
fn crate_of(path: &str) -> &str {
    path.split_once("/src/").map_or(path, |(owner, _)| owner)
}

/// What `owners` and `anyone` find of the programs the sources start: each
/// start outside the crates that may start it, or of a program with no
/// `started_by` crate, and the errors for the rows, the crates in them, and
/// the entries of `anyone` that the sources no longer bear out. A crate that
/// does not start its program stays while `still` holds a string that names
/// the program, since that is the program on its way there.
fn program_owner_findings(
    programs: &Programs,
    owners: &[OutsideInterface],
    anyone: &[(&str, &str)],
    still: &[(&str, &str)],
) -> (BTreeSet<Spelled>, Vec<String>) {
    let mut elsewhere = BTreeSet::new();
    let mut started_by: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (path, literal) in &programs.named {
        let program = program_of(literal);
        let by = crate_of(path);
        if anyone.iter().any(|(free, _)| *free == program) {
            started_by.entry(program).or_default().insert(by);
            continue;
        }
        let error = match owners.iter().find(|row| row.name == program) {
            Some(row) if row.started_by.contains(&by) => {
                started_by.entry(program).or_default().insert(by);
                continue;
            }
            Some(row) if !row.started_by.is_empty() => {
                let crates: Vec<String> = row.started_by.iter().map(|owner| format!("`{owner}`")).collect();
                format!(
                    "`{program}` is started by {} alone; ask for what it does there, or add `{by}` to `started_by` in OUTSIDE_INTERFACE_OWNERS",
                    crates.join(" and ")
                )
            }
            Some(_) => format!(
                "`{program}` is started here and no crate is on record as starting it: add `{by}` to `started_by` for `{program}` in OUTSIDE_INTERFACE_OWNERS"
            ),
            None => format!(
                "`{program}` is started here and no crate is on record as running it: add `{program}` with `started_by: &[\"{by}\"]` to OUTSIDE_INTERFACE_OWNERS, or name the program in PROGRAMS_ANYONE_RUNS with why it is no interface of its own"
            ),
        };
        elsewhere.insert(Spelled {
            path: path.clone(),
            literal: literal.clone(),
            error,
        });
    }
    let on_its_way = |program: &str| still.iter().any(|(_, literal)| program_of(literal) == program);
    let mut errors = Vec::new();
    for row in owners {
        let program = row.name;
        if row.spelled_by.is_empty() && row.started_by.is_empty() {
            errors.push(format!(
                "OUTSIDE_INTERFACE_OWNERS lists `{program}` with neither `spelled_by` nor `started_by`: remove the row"
            ));
            continue;
        }
        if row.started_by.is_empty() {
            continue;
        }
        let started = started_by.get(program);
        if started.is_none() && !on_its_way(program) {
            if row.spelled_by.is_empty() {
                errors.push(format!(
                    "OUTSIDE_INTERFACE_OWNERS lists `{program}` as a program its owners start, and none of them starts it now: remove the row"
                ));
            } else {
                errors.push(format!(
                    "OUTSIDE_INTERFACE_OWNERS lists `started_by` for `{program}`, and none of those crates starts it now: clear `started_by`"
                ));
            }
            continue;
        }
        for owner in row.started_by {
            if !started.is_some_and(|started| started.contains(owner)) && !on_its_way(program) {
                errors.push(format!(
                    "OUTSIDE_INTERFACE_OWNERS lists `{owner}` in `started_by` for `{program}`, and it does not start that program now: remove it from `started_by`"
                ));
            }
        }
    }
    for (program, reason) in anyone {
        if reason.trim().is_empty() {
            errors.push(format!(
                "PROGRAMS_ANYONE_RUNS lists `{program}` with no reason: say why it is no interface of its own"
            ));
        }
        if owners
            .iter()
            .any(|row| row.name == *program && !row.started_by.is_empty())
        {
            errors.push(format!(
                "PROGRAMS_ANYONE_RUNS lists `{program}`, which OUTSIDE_INTERFACE_OWNERS gives starters: keep one of the two"
            ));
        }
        if !started_by.contains_key(program) {
            errors.push(format!(
                "PROGRAMS_ANYONE_RUNS lists `{program}`, kept because \"{reason}\", but no crate starts it now: remove the entry"
            ));
        }
    }
    (elsewhere, errors)
}

/// The errors for each start of `programs` that no string names and
/// `listed` does not, and for each entry of `listed` that gives no reason
/// or whose function starts nothing so.
fn unnamed_start_errors(programs: &Programs, listed: &[(&str, &str, &str)]) -> Vec<String> {
    let named = |function: &str| {
        if function.is_empty() {
            "code outside a function".to_owned()
        } else {
            format!("`{function}`")
        }
    };
    let mut errors: Vec<String> = programs
        .unnamed
        .iter()
        .filter(|(path, function)| !listed.iter().any(|(file, within, _)| path == file && function == within))
        .map(|(path, function)| {
            format!(
                "{path}: {} starts a program that no string names: give the start a string, a constant, or a parameter that every caller gives one, or add `(\"{path}\", \"{function}\", …)` to PROGRAMS_NAMED_AS_THEY_RUN with where the name comes from",
                named(function)
            )
        })
        .collect();
    for (path, function, reason) in listed {
        if reason.trim().is_empty() {
            errors.push(format!(
                "PROGRAMS_NAMED_AS_THEY_RUN lists {} of `{path}` with no reason: say where the program's name comes from",
                named(function)
            ));
        }
        if !programs.unnamed.contains(&((*path).to_owned(), (*function).to_owned())) {
            errors.push(format!(
                "PROGRAMS_NAMED_AS_THEY_RUN lists {} of `{path}`, but it starts no program that no string names now: remove the entry",
                named(function)
            ));
        }
    }
    errors
}

/// Each string outside tests that `spells` holds to spell something of
/// `owners` in a file outside its owner's crate, with what `error` says of
/// it.
fn spelled_outside_their_owner(
    files: &[SourceFile<'_, String>],
    owners: &[(&str, &str)],
    spells: fn(&str, &str) -> bool,
    error: fn(&str, &str) -> String,
) -> BTreeSet<Spelled> {
    let mut spelled = BTreeSet::new();
    for file in files {
        if file.test_only {
            continue;
        }
        let path = file.path;
        for token in &file.code {
            let Token::Text(text) = token else {
                continue;
            };
            for (owned, owner) in owners {
                if spells(text, owned) && !path.starts_with(&format!("{owner}/src/")) {
                    spelled.insert(Spelled {
                        path: path.clone(),
                        literal: text.clone(),
                        error: error(owned, owner),
                    });
                }
            }
        }
    }
    spelled
}

fn phrases_spelled_outside_their_owner(files: &[SourceFile<'_, String>], owners: &[(&str, &str)]) -> BTreeSet<Spelled> {
    spelled_outside_their_owner(
        files,
        owners,
        |text, phrase| text.contains(phrase),
        |phrase, owner| {
            format!(
                "the words `{phrase}` are written and read by `{owner}`; ask it what a message means and do not match its text"
            )
        },
    )
}

/// Whether `text` holds `name` as whole path segments: at its start or
/// after a `/`, and at its end or before a `/`. A name that starts with a
/// `/` brings that one with it.
fn names_as_path_segments(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(start, found)| {
        let (before, after) = (&text[..start], &text[start + found.len()..]);
        (before.is_empty() || before.ends_with('/') || name.starts_with('/'))
            && (after.is_empty() || after.starts_with('/'))
    })
}

fn named_by(name: &str, owner: &str) -> String {
    format!("`{name}` is named by `{owner}`; take the name from there and do not spell it again")
}

fn names_spelled_outside_their_owner(files: &[SourceFile<'_, String>], owners: &[(&str, &str)]) -> BTreeSet<Spelled> {
    spelled_outside_their_owner(files, owners, names_as_path_segments, named_by)
}

/// Whether `text` holds `name` as a whole word: with no letter, digit, or
/// `_` before it or after it.
fn names_as_a_whole_word(text: &str, name: &str) -> bool {
    let part_of_a_word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(start, found)| {
        !text[..start].ends_with(part_of_a_word) && !text[start + found.len()..].starts_with(part_of_a_word)
    })
}

fn environment_names_spelled_outside_their_owner(
    files: &[SourceFile<'_, String>],
    owners: &[(&str, &str)],
) -> BTreeSet<Spelled> {
    spelled_outside_their_owner(files, owners, names_as_a_whole_word, named_by)
}

/// Each string outside tests that holds a name of `owners` as a whole word,
/// in a file outside every crate that may spell the name.
fn outside_interfaces_spelled_outside_their_owners(
    files: &[SourceFile<'_, String>],
    owners: &[(&str, &[&str])],
) -> BTreeSet<Spelled> {
    let mut spelled = BTreeSet::new();
    for file in files {
        if file.test_only {
            continue;
        }
        for token in &file.code {
            let Token::Text(text) = token else {
                continue;
            };
            for &(name, crates) in owners {
                if !names_as_a_whole_word(text, name)
                    || crates
                        .iter()
                        .any(|owner| file.path.starts_with(&format!("{owner}/src/")))
                {
                    continue;
                }
                let crates: Vec<String> = crates.iter().map(|owner| format!("`{owner}`")).collect();
                spelled.insert(Spelled {
                    path: file.path.clone(),
                    literal: text.clone(),
                    error: format!(
                        "`{name}` is driven by {} alone; ask for what it does there and do not spell it again",
                        crates.join(" and ")
                    ),
                });
            }
        }
    }
    spelled
}

/// The errors for each file outside tests that writes code of `owners`
/// outside the crates that may and that `still` does not excuse, and for
/// each entry of `still` that excuses none.
fn code_owner_errors(
    files: &[SourceFile<'_, String>],
    owners: &[(&str, &[&str], &str)],
    still: &[(&str, &str)],
) -> Vec<String> {
    let spelled: Vec<Vec<Token>> = owners.iter().map(|(code, ..)| code_tokens(code)).collect();
    let mut written = BTreeSet::new();
    let mut errors = Vec::new();
    for file in files {
        if file.test_only {
            continue;
        }
        for (&(code, crates, instead), tokens) in owners.iter().zip(&spelled) {
            let writes_it = !tokens.is_empty() && file.code.windows(tokens.len()).any(|window| window == tokens);
            if !writes_it
                || crates
                    .iter()
                    .any(|owner| file.path.starts_with(&format!("{owner}/src/")))
            {
                continue;
            }
            written.insert((file.path.as_str(), code));
            if !still.contains(&(file.path.as_str(), code)) {
                let crates: Vec<String> = crates.iter().map(|owner| format!("`{owner}`")).collect();
                errors.push(format!(
                    "{}: `{code}` is written by {} alone: {instead}",
                    file.path,
                    crates.join(" and ")
                ));
            }
        }
    }
    errors.sort();
    for entry in still {
        if !written.contains(entry) {
            let (path, code) = entry;
            errors.push(format!(
                "STILL_WRITTEN lists `{path}` for `{code}`, but the file no longer writes it: remove the entry"
            ));
        }
    }
    errors
}

/// Reads what Cargo compiles of the crate at `manifest_path` outside its
/// tests: every Rust file under its `src`, and a `build.rs` beside the
/// manifest. Each path is from `repo_root`.
fn read_member_sources(
    repo_root: &Path,
    manifest_path: &Path,
    files: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    let Some(member) = manifest_path.parent() else {
        return Ok(());
    };
    let src = member.join("src");
    if src.is_dir() {
        read_rust_sources(repo_root, &src, files)?;
    }
    let build_script = member.join("build.rs");
    if build_script.is_file() {
        let source = fs::read_to_string(&build_script)
            .map_err(|err| format!("failed to read {}: {err}", build_script.display()))?;
        files.push((
            build_script
                .strip_prefix(repo_root)
                .unwrap_or(&build_script)
                .to_path_buf(),
            source,
        ));
    }
    Ok(())
}

pub(crate) fn check_unsafe_code(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut files = Vec::new();
    for manifest_path in member_manifests {
        if let Err(err) = read_member_sources(repo_root, manifest_path, &mut files) {
            errors.push(err);
        }
    }
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect();
    errors.extend(unsafe_code_errors(&files, UNSAFE_FILES));
}

fn unsafe_code_errors(files: &[(String, String)], allowed: &[(&str, &str)]) -> Vec<String> {
    let holds_unsafe: BTreeSet<&str> = read_code(files)
        .into_iter()
        .filter(|file| {
            !file.test_only
                && file
                    .code
                    .iter()
                    .any(|token| matches!(token, Token::Ident(word) if word == "unsafe"))
        })
        .map(|file| file.path.as_str())
        .collect();
    let mut errors = Vec::new();
    let covers = |entry: &str, path: &str| {
        path == entry
            || (!entry.ends_with(".rs") && path.strip_prefix(entry).is_some_and(|inside| inside.starts_with('/')))
    };
    for path in &holds_unsafe {
        if !allowed.iter().any(|(entry, _)| covers(entry, path)) {
            errors.push(format!(
                "{path}: a crate holds `unsafe` code only in the files UNSAFE_FILES names; use a safe call from `rustix` or a library of ours, or name the file there with the reason"
            ));
        }
    }
    for (entry, reason) in allowed {
        if !holds_unsafe.iter().any(|path| covers(entry, path)) {
            errors.push(format!(
                "UNSAFE_FILES lists `{entry}`, kept because \"{reason}\", but it holds no `unsafe` code now: remove the entry"
            ));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_file_name_errors(files: &[(String, String)], owners: &[(&str, &str)]) -> Vec<String> {
        still_spelled_errors(&names_spelled_outside_their_owner(&read_code(files), owners), &[])
    }

    fn phrase_errors(files: &[(String, String)], owners: &[(&str, &str)]) -> Vec<String> {
        still_spelled_errors(&phrases_spelled_outside_their_owner(&read_code(files), owners), &[])
    }

    #[test]
    fn a_name_with_one_owner_is_matched_as_whole_path_segments() {
        let name = ".config/crowbaros";
        for spells_it in [
            ".config/crowbaros",
            "~/.config/crowbaros",
            ".config/crowbaros/recipes",
            "~/.config/crowbaros/harnesses/{slug}",
            "{home}/.config/crowbaros/",
        ] {
            assert!(names_as_path_segments(spells_it, name), "{spells_it}");
        }
        for spells_another in [
            ".config/crowbaros-shell",
            ".config/crowbaros.d/recipes",
            "my.config/crowbaros",
            "~/.config/crowbarosd/x and ~/x.config/crowbaros",
            "kept in .config/crowbaros, by default",
            ".config",
            "",
        ] {
            assert!(!names_as_path_segments(spells_another, name), "{spells_another}");
        }
        assert!(names_as_path_segments(
            "~/.config/crowbaros-shell and ~/.config/crowbaros/themes",
            name
        ));

        let rooted = "/usr/share/crowbaros/recipes";
        assert!(names_as_path_segments(
            "/usr/share/crowbaros/recipes/{recipe}.toml",
            rooted
        ));
        assert!(names_as_path_segments("{root}/usr/share/crowbaros/recipes", rooted));
        assert!(!names_as_path_segments("/usr/share/crowbaros/recipes.d", rooted));
        assert!(!names_as_path_segments("/usr/share/crowbaros", rooted));
    }

    #[test]
    fn only_the_actions_crate_names_window_storage() {
        let source = r#"
            const PLACEMENT: &str = "windows.json";
            const LOCK: &str = "windows.lock";
        "#;
        let files = [
            ("libs/crowbar-actions/src/store.rs".to_owned(), source.to_owned()),
            ("libs/crowbar-theme/src/store.rs".to_owned(), source.to_owned()),
        ];
        let errors = settings_file_name_errors(&files, SETTINGS_FILE_OWNERS);
        let names = ["windows.json", "windows.lock"];
        assert_eq!(errors.len(), names.len(), "{errors:?}");
        for name in names {
            let expected = format!(
                "libs/crowbar-theme/src/store.rs: {}",
                named_by(name, "libs/crowbar-actions")
            );
            assert!(errors.iter().any(|error| error.starts_with(&expected)), "{errors:?}");
        }
    }

    #[test]
    fn a_folder_with_one_owner_is_not_spelled_with_more_path_after_it() {
        let owners = [
            (".config/crowbaros", "libs/crowbar-fs"),
            ("active.json", "libs/crowbar-theme"),
            ("/usr/share/crowbaros-shell", "libs/crowbar-theme"),
        ];
        let files = [
            (
                "libs/crowbar-fs/src/paths.rs".to_owned(),
                "pub const CONFIG_DIR: &str = \".config/crowbaros\";\n".to_owned(),
            ),
            (
                "libs/crowbar-theme/src/store.rs".to_owned(),
                concat!(
                    "pub const SHELL_ASSETS_DIR: &str = \"/usr/share/crowbaros-shell\";\n",
                    "const SAVED: &str = \".config/crowbaros/active.json\";\n",
                )
                .to_owned(),
            ),
            (
                "libs/crowbar-vendor-apps/src/store.rs".to_owned(),
                concat!(
                    "const RECIPES: &str = \".config/crowbaros/recipes\";\n",
                    "const AGAIN: &str = \".config/crowbaros/recipes\";\n",
                    "const OTHER: &str = \".config/crowbaros-recipes\";\n",
                    "const ICONS: &str = \"/usr/share/crowbaros-shell/icons\";\n",
                    "const SHELLS: &str = \"/usr/share/crowbaros-shells\";\n",
                )
                .to_owned(),
            ),
        ];
        assert_eq!(
            settings_file_name_errors(&files, &owners),
            [
                "libs/crowbar-theme/src/store.rs: `.config/crowbaros` is named by `libs/crowbar-fs`; take the name from there and do not spell it again: \".config/crowbaros/active.json\"",
                "libs/crowbar-vendor-apps/src/store.rs: `.config/crowbaros` is named by `libs/crowbar-fs`; take the name from there and do not spell it again: \".config/crowbaros/recipes\"",
                "libs/crowbar-vendor-apps/src/store.rs: `/usr/share/crowbaros-shell` is named by `libs/crowbar-theme`; take the name from there and do not spell it again: \"/usr/share/crowbaros-shell/icons\"",
            ]
        );
    }

    #[test]
    fn a_string_still_to_be_fixed_is_let_be_until_its_file_no_longer_holds_it() {
        let names = [(".config/crowbaros", "libs/crowbar-fs")];
        let phrases = [("mcp__crowbar__", "libs/crowbar-protocol")];
        let files = [
            (
                "apps/lever-settings/src/state/wizard.rs".to_owned(),
                "const HOME: &str = \"~/.config/crowbaros/harnesses/{slug}\";\nconst SAID: &str = \"kept in \\\"~/.config/crowbaros/\\\"\";\n".to_owned(),
            ),
            (
                "lever/src/mcp.rs".to_owned(),
                "fn full(name: &str) -> String { format!(\"mcp__crowbar__{name}\") }\n".to_owned(),
            ),
        ];
        let spelled = |files: &[(String, String)]| {
            let files = read_code(files);
            let mut spelled = names_spelled_outside_their_owner(&files, &names);
            spelled.extend(phrases_spelled_outside_their_owner(&files, &phrases));
            spelled
        };
        let still = [
            (
                "apps/lever-settings/src/state/wizard.rs",
                "~/.config/crowbaros/harnesses/{slug}",
            ),
            (
                "apps/lever-settings/src/state/wizard.rs",
                "kept in \\\"~/.config/crowbaros/\\\"",
            ),
            ("lever/src/mcp.rs", "mcp__crowbar__{name}"),
        ];
        assert_eq!(still_spelled_errors(&spelled(&files), &still), Vec::<String>::new());

        assert_eq!(
            still_spelled_errors(&spelled(&files), &still[..1]),
            [
                "apps/lever-settings/src/state/wizard.rs: `.config/crowbaros` is named by `libs/crowbar-fs`; take the name from there and do not spell it again: \"kept in \\\\\\\"~/.config/crowbaros/\\\\\\\"\"",
                "lever/src/mcp.rs: the words `mcp__crowbar__` are written and read by `libs/crowbar-protocol`; ask it what a message means and do not match its text: \"mcp__crowbar__{name}\"",
            ]
        );

        assert_eq!(
            still_spelled_errors(&spelled(&files[..1]), &still),
            [
                "STILL_SPELLED lists \"mcp__crowbar__{name}\" in `lever/src/mcp.rs`, but the file no longer spells a name or words with one owner there: remove the entry"
            ]
        );
        let elsewhere = [("lever/src/mcp.rs", "~/.config/crowbaros/harnesses/{slug}")];
        let errors = still_spelled_errors(&spelled(&files[..1]), &elsewhere);
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors[2].starts_with("STILL_SPELLED lists "), "{errors:?}");
    }

    #[test]
    fn an_outside_interface_is_spelled_by_its_owners_and_nowhere_else() {
        let owners: [(&str, &[&str]); 3] = [
            ("xbps-query", &["libs/crowbar-actions", "base/helpers"]),
            ("wpctl", &["libs/crowbar-actions"]),
            ("org.bluez", &["libs/crowbar-actions"]),
        ];
        let files = [
            (
                "libs/crowbar-actions/src/software/xbps.rs".to_owned(),
                "const QUERY: &str = \"/usr/bin/xbps-query\";\nconst VOLUME: &str = \"wpctl\";\nconst BLUEZ: &str = \"org.bluez\";\n".to_owned(),
            ),
            (
                "base/helpers/src/root_helper/acts.rs".to_owned(),
                "const QUERY: &str = \"xbps-query\";\nconst VOLUME: &str = \"/usr/bin/wpctl\";\n".to_owned(),
            ),
            (
                "apps/software/src/main.rs".to_owned(),
                concat!(
                    "// runs xbps-query\n",
                    "fn installed() -> Command { Command::new(\"xbps-query\") }\n",
                    "fn rooted() -> Command { Command::new(\"/usr/bin/xbps-query\") }\n",
                    "const SAID: &str = \"xbps-query -l failed: {err}\";\n",
                    "const OTHERS: [&str; 3] = [\"xbps-queryd\", \"my_xbps-query\", \"xbps\"];\n",
                    "#[cfg(test)]\nmod tests { const QUERY: &str = \"xbps-query\"; }\n",
                )
                .to_owned(),
            ),
            (
                "base/launcher/src/quick_controls.rs".to_owned(),
                concat!(
                    "const ADAPTER: &str = \"org.bluez.Adapter1\";\n",
                    "const PATH: &str = \"/org/bluez/hci0\";\n",
                    "const MUTE: &str = \"wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle\";\n",
                )
                .to_owned(),
            ),
            ("apps/software/src/checks.rs".to_owned(), "const QUERY: &str = \"xbps-query\";\n".to_owned()),
            ("apps/software/src/lib.rs".to_owned(), "#[cfg(test)]\nmod checks;\n".to_owned()),
        ];
        let spelled = outside_interfaces_spelled_outside_their_owners(&read_code(&files), &owners);
        assert_eq!(
            kept_outside_name_errors(&spelled, &[]),
            [
                "apps/software/src/main.rs: `xbps-query` is driven by `libs/crowbar-actions` and `base/helpers` alone; ask for what it does there and do not spell it again: \"/usr/bin/xbps-query\"",
                "apps/software/src/main.rs: `xbps-query` is driven by `libs/crowbar-actions` and `base/helpers` alone; ask for what it does there and do not spell it again: \"xbps-query\"",
                "apps/software/src/main.rs: `xbps-query` is driven by `libs/crowbar-actions` and `base/helpers` alone; ask for what it does there and do not spell it again: \"xbps-query -l failed: {err}\"",
                "base/helpers/src/root_helper/acts.rs: `wpctl` is driven by `libs/crowbar-actions` alone; ask for what it does there and do not spell it again: \"/usr/bin/wpctl\"",
                "base/launcher/src/quick_controls.rs: `org.bluez` is driven by `libs/crowbar-actions` alone; ask for what it does there and do not spell it again: \"org.bluez.Adapter1\"",
                "base/launcher/src/quick_controls.rs: `wpctl` is driven by `libs/crowbar-actions` alone; ask for what it does there and do not spell it again: \"wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle\"",
            ]
        );
    }

    #[test]
    fn an_outside_name_spelled_outside_its_owners_stays_only_with_a_reason_and_while_its_file_holds_it() {
        let owners: [(&str, &[&str]); 2] = [
            ("xbps-query", &["libs/crowbar-actions", "base/helpers"]),
            ("org.bluez", &["libs/crowbar-actions"]),
        ];
        let files = [
            (
                "apps/shell/src/gallery/fixtures.rs".to_owned(),
                "const TYPED: &str = \"xbps-query -f restic | grep sv\";\n".to_owned(),
            ),
            (
                "apps/studio-settings/src/bluetooth.rs".to_owned(),
                concat!(
                    "#[zbus::interface(name = \"org.bluez.Agent1\")]\nimpl Agent {}\n",
                    "const ADAPTER: &str = \"org.bluez.Adapter1\";\n",
                )
                .to_owned(),
            ),
        ];
        let spelled = outside_interfaces_spelled_outside_their_owners(&read_code(&files), &owners);
        let kept = [
            (
                "apps/shell/src/gallery/fixtures.rs",
                "xbps-query -f restic | grep sv",
                "sample text, which nothing runs",
            ),
            (
                "apps/studio-settings/src/bluetooth.rs",
                "org.bluez.Agent1",
                "an attribute takes a literal alone",
            ),
            (
                "apps/studio-settings/src/bluetooth.rs",
                "org.bluez.Adapter1",
                "an adapter is asked for by this name",
            ),
        ];
        assert_eq!(kept_outside_name_errors(&spelled, &kept), Vec::<String>::new());

        assert_eq!(
            kept_outside_name_errors(&spelled, &kept[..2]),
            [
                "apps/studio-settings/src/bluetooth.rs: `org.bluez` is driven by `libs/crowbar-actions` alone; ask for what it does there and do not spell it again: \"org.bluez.Adapter1\""
            ]
        );

        let gone = outside_interfaces_spelled_outside_their_owners(&read_code(&files[..1]), &owners);
        assert_eq!(
            kept_outside_name_errors(&gone, &kept[..2]),
            [
                "OUTSIDE_NAMES_KEPT lists \"org.bluez.Agent1\" in `apps/studio-settings/src/bluetooth.rs`, kept because \"an attribute takes a literal alone\", but the file no longer spells an outside interface there: remove the entry"
            ]
        );

        let elsewhere = [(
            "apps/studio-settings/src/network.rs",
            "org.bluez.Agent1",
            "an attribute takes a literal alone",
        )];
        let errors = kept_outside_name_errors(&spelled, &elsewhere);
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(errors[3].starts_with("OUTSIDE_NAMES_KEPT lists "), "{errors:?}");

        let unexplained = [kept[0], (kept[1].0, kept[1].1, " "), kept[2]];
        assert_eq!(
            kept_outside_name_errors(&spelled, &unexplained),
            [
                "OUTSIDE_NAMES_KEPT lists \"org.bluez.Agent1\" in `apps/studio-settings/src/bluetooth.rs` with no reason: say why no name of an owner's can stand there"
            ]
        );
    }

    fn programs(files: &[(&str, &str)]) -> Programs {
        let files: Vec<(String, String)> = files
            .iter()
            .map(|&(path, source)| (path.to_owned(), source.to_owned()))
            .collect();
        program_starts(read_code(&files))
    }

    fn program_errors(
        files: &[(&str, &str)],
        owners: &[OutsideInterface],
        anyone: &[(&str, &str)],
        kept: &[(&str, &str, &str)],
        still: &[(&str, &str)],
    ) -> Vec<String> {
        let (started, mut table_errors) = program_owner_findings(&programs(files), owners, anyone, still);
        let mut errors = outside_name_errors(started, kept, still);
        errors.append(&mut table_errors);
        errors
    }

    const STARTS: [(&str, &str); 5] = [
        (
            "libs/crowbar-actions/src/pw_mon.rs",
            "pub const PROGRAM: &str = \"pw-mon\";\n",
        ),
        (
            "apps/studio-settings/src/sound.rs",
            concat!(
                "use crowbar_actions::pw_mon;\n",
                "fn watch() -> Command { Command::new(pw_mon::PROGRAM) }\n",
                "fn addresses() -> Command { Command::new(\"ip\") }\n",
                "fn label() -> &'static str { \"an ip address, read with ip\" }\n",
                "#[cfg(test)]\nmod tests { fn t() { Command::new(\"sleep\").spawn(); } }\n",
            ),
        ),
        (
            "base/helpers/src/snapshots.rs",
            concat!(
                "fn command(program: &str, args: &[&str]) -> Output { Command::new(program).args(args).output() }\n",
                "fn mounted() { command(\"/usr/bin/findmnt\", &[\"-n\"]); }\n",
                "fn shell() -> Command { Command::new(\"/bin/sh\") }\n",
            ),
        ),
        (
            "apps/files/src/launcher.rs",
            "fn open() { Command::new(\"xdg-open\").spawn(); }\nfn mounted() { Command::new(\"findmnt\").spawn(); }\n",
        ),
        (
            "apps/shell/src/screenshot.rs",
            "fn capture() { Command::new(\"timeout\").args([\"10\", \"grim\"]).output(); }\n",
        ),
    ];

    const STARTED: [OutsideInterface; 4] = [
        OutsideInterface {
            name: "pw-mon",
            spelled_by: &["libs/crowbar-actions"],
            started_by: &["apps/studio-settings"],
        },
        OutsideInterface {
            name: "ip",
            spelled_by: &[],
            started_by: &["apps/studio-settings"],
        },
        OutsideInterface {
            name: "findmnt",
            spelled_by: &[],
            started_by: &["base/helpers", "apps/files"],
        },
        OutsideInterface {
            name: "xdg-open",
            spelled_by: &[],
            started_by: &["apps/files"],
        },
    ];

    const ANYONE: [(&str, &str); 2] = [
        ("sh", "the shell every system has"),
        ("timeout", "it runs what it is given"),
    ];

    #[test]
    fn every_program_a_crate_starts_has_a_row_that_names_the_crate() {
        assert_eq!(
            program_errors(&STARTS, &STARTED, &ANYONE, &[], &[]),
            Vec::<String>::new()
        );

        let spelled_whole = [("xbps-query", &["libs/crowbar-actions"][..])];
        let files: Vec<(String, String)> = STARTS
            .iter()
            .map(|&(path, source)| (path.to_owned(), source.to_owned()))
            .collect();
        assert!(
            outside_interfaces_spelled_outside_their_owners(&read_code(&files), &spelled_whole).is_empty(),
            "the rows held wherever a string spells them say nothing of a program with no row"
        );

        assert_eq!(
            program_errors(&STARTS, &STARTED[..2], &ANYONE[..1], &[], &[]),
            [
                "apps/files/src/launcher.rs: `findmnt` is started here and no crate is on record as running it: add `findmnt` with `started_by: &[\"apps/files\"]` to OUTSIDE_INTERFACE_OWNERS, or name the program in PROGRAMS_ANYONE_RUNS with why it is no interface of its own: \"findmnt\"",
                "apps/files/src/launcher.rs: `xdg-open` is started here and no crate is on record as running it: add `xdg-open` with `started_by: &[\"apps/files\"]` to OUTSIDE_INTERFACE_OWNERS, or name the program in PROGRAMS_ANYONE_RUNS with why it is no interface of its own: \"xdg-open\"",
                "apps/shell/src/screenshot.rs: `timeout` is started here and no crate is on record as running it: add `timeout` with `started_by: &[\"apps/shell\"]` to OUTSIDE_INTERFACE_OWNERS, or name the program in PROGRAMS_ANYONE_RUNS with why it is no interface of its own: \"timeout\"",
                "base/helpers/src/snapshots.rs: `findmnt` is started here and no crate is on record as running it: add `findmnt` with `started_by: &[\"base/helpers\"]` to OUTSIDE_INTERFACE_OWNERS, or name the program in PROGRAMS_ANYONE_RUNS with why it is no interface of its own: \"/usr/bin/findmnt\"",
            ]
        );

        let mut elsewhere = STARTS.to_vec();
        elsewhere.push((
            "apps/monitor/src/system.rs",
            concat!(
                "const MONITOR: &str = \"pw-mon\";\n",
                "fn watch() { Command::new(MONITOR).spawn(); }\n",
                "fn addresses() { Command::new(\"/usr/bin/ip\").spawn(); }\n",
                "fn shell() { Command::new(\"sh\").spawn(); }\n",
            ),
        ));
        assert_eq!(
            program_errors(&elsewhere, &STARTED, &ANYONE, &[], &[]),
            [
                "apps/monitor/src/system.rs: `ip` is started by `apps/studio-settings` alone; ask for what it does there, or add `apps/monitor` to `started_by` in OUTSIDE_INTERFACE_OWNERS: \"/usr/bin/ip\"",
                "apps/monitor/src/system.rs: `pw-mon` is started by `apps/studio-settings` alone; ask for what it does there, or add `apps/monitor` to `started_by` in OUTSIDE_INTERFACE_OWNERS: \"pw-mon\"",
            ]
        );
    }

    #[test]
    fn a_crate_starting_a_program_through_another_crates_constant_is_the_starter() {
        let files = [
            ("libs/a/src/lib.rs", "pub const PROG: &str = \"/usr/bin/wpctl\";\n"),
            ("apps/b/src/main.rs", "fn run() { Command::new(a::PROG).status(); }\n"),
        ];
        let spelling_only = [OutsideInterface {
            name: "wpctl",
            spelled_by: &["libs/a"],
            started_by: &[],
        }];
        assert_eq!(
            program_errors(&files, &spelling_only, &[], &[], &[]),
            [
                "apps/b/src/main.rs: `wpctl` is started here and no crate is on record as starting it: add `apps/b` to `started_by` for `wpctl` in OUTSIDE_INTERFACE_OWNERS: \"/usr/bin/wpctl\""
            ]
        );
        let blamed_on_a = [OutsideInterface {
            name: "wpctl",
            spelled_by: &["libs/a"],
            started_by: &["libs/a"],
        }];
        assert_eq!(
            program_errors(&files, &blamed_on_a, &[], &[], &[]),
            [
                "apps/b/src/main.rs: `wpctl` is started by `libs/a` alone; ask for what it does there, or add `apps/b` to `started_by` in OUTSIDE_INTERFACE_OWNERS: \"/usr/bin/wpctl\"",
                "OUTSIDE_INTERFACE_OWNERS lists `started_by` for `wpctl`, and none of those crates starts it now: clear `started_by`",
            ]
        );
        let accurate = [OutsideInterface {
            name: "wpctl",
            spelled_by: &["libs/a"],
            started_by: &["apps/b"],
        }];
        assert_eq!(program_errors(&files, &accurate, &[], &[], &[]), Vec::<String>::new());
        let owned_files: Vec<(String, String)> = files
            .iter()
            .map(|&(path, source)| (path.to_owned(), source.to_owned()))
            .collect();
        let spelled_whole: Vec<(&str, &[&str])> = accurate
            .iter()
            .filter(|row| !row.spelled_by.is_empty())
            .map(|row| (row.name, row.spelled_by))
            .collect();
        assert_eq!(
            outside_interfaces_spelled_outside_their_owners(&read_code(&owned_files), &spelled_whole),
            BTreeSet::new()
        );
    }

    #[test]
    fn a_row_a_crate_in_it_and_a_program_anyone_runs_leave_once_nothing_starts_them() {
        let mut rows = STARTED.to_vec();
        rows.push(OutsideInterface {
            name: "pdfinfo",
            spelled_by: &[],
            started_by: &["apps/viewer"],
        });
        rows[2] = OutsideInterface {
            name: "findmnt",
            spelled_by: &[],
            started_by: &["base/helpers", "apps/files", "apps/monitor"],
        };
        rows.push(OutsideInterface {
            name: "wpctl",
            spelled_by: &["libs/crowbar-actions"],
            started_by: &[],
        });
        let anyone = [
            ANYONE[0],
            ANYONE[1],
            ("sleep", " "),
            ("ip", "anyone may ask for an address"),
        ];
        assert_eq!(
            program_errors(&STARTS, &rows, &anyone, &[], &[]),
            [
                "OUTSIDE_INTERFACE_OWNERS lists `apps/monitor` in `started_by` for `findmnt`, and it does not start that program now: remove it from `started_by`",
                "OUTSIDE_INTERFACE_OWNERS lists `pdfinfo` as a program its owners start, and none of them starts it now: remove the row",
                "PROGRAMS_ANYONE_RUNS lists `sleep` with no reason: say why it is no interface of its own",
                "PROGRAMS_ANYONE_RUNS lists `sleep`, kept because \" \", but no crate starts it now: remove the entry",
                "PROGRAMS_ANYONE_RUNS lists `ip`, which OUTSIDE_INTERFACE_OWNERS gives starters: keep one of the two",
            ]
        );
    }

    #[test]
    fn a_program_on_its_way_to_its_owner_is_let_be_where_it_is_still_named_until_it_no_longer_is() {
        let moving = [
            STARTS[2],
            STARTS[3],
            STARTS[4],
            (
                "apps/studio-settings/src/sound.rs",
                "fn addresses() -> Command { Command::new(\"ip\") }\n",
            ),
            (
                "apps/monitor/src/watch.rs",
                "fn watch() -> Command { Command::new(\"pw-mon\") }\n",
            ),
        ];
        let still = [("apps/monitor/src/watch.rs", "pw-mon")];
        assert_eq!(
            program_errors(&moving, &STARTED, &ANYONE, &[], &still),
            Vec::<String>::new()
        );
        assert_eq!(
            program_errors(&moving, &STARTED, &ANYONE, &[], &[]),
            [
                "apps/monitor/src/watch.rs: `pw-mon` is started by `apps/studio-settings` alone; ask for what it does there, or add `apps/monitor` to `started_by` in OUTSIDE_INTERFACE_OWNERS: \"pw-mon\"",
                "OUTSIDE_INTERFACE_OWNERS lists `started_by` for `pw-mon`, and none of those crates starts it now: clear `started_by`",
            ]
        );
        assert_eq!(
            program_errors(&STARTS, &STARTED, &ANYONE, &[], &still),
            [
                "OUTSIDE_NAMES_STILL_SPELLED lists \"pw-mon\" in `apps/monitor/src/watch.rs`, but the file no longer names an outside interface there: remove the entry"
            ]
        );
    }

    #[test]
    fn a_string_that_names_a_program_and_starts_none_is_not_a_start() {
        let mut files = STARTS.to_vec();
        files.push((
            "apps/shell/src/gallery/scenes.rs",
            "fn sample() -> Harness { Harness { program: \"/usr/local/bin/local-acp\".into(), opener: \"/usr/bin/xdg-open\".into() } }\n",
        ));
        assert_eq!(
            program_errors(&files, &STARTED, &ANYONE, &[], &[]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_start_no_string_names_is_listed_with_where_its_name_comes_from() {
        let files = [
            (
                "lever/src/sys/spawn.rs",
                "pub fn harness_command(program: &str, args: &[String]) -> Command { Command::new(program) }\n",
            ),
            (
                "lever/src/acp/mod.rs",
                "fn spawn(config: &Config) { sys::harness_command(&config.program, &config.args).spawn(); }\nfn stub() { sys::harness_command(\"opencode\", &[]).spawn(); }\n",
            ),
            (
                "libs/crowbar-vendor-apps/src/step.rs",
                "fn run(step: &Step) { Command::new(&step.run[0]).spawn(); }\nconst STEP: fn(&Step) = |step| { Command::new(&step.run[0]).spawn(); };\n",
            ),
        ];
        let found = programs(&files);
        let listed = [
            ("lever/src/acp/mod.rs", "spawn", "the program a harness's settings name"),
            (
                "libs/crowbar-vendor-apps/src/step.rs",
                "run",
                "the program a recipe's step names",
            ),
            (
                "libs/crowbar-vendor-apps/src/step.rs",
                "",
                "the program a recipe's step names",
            ),
        ];
        assert_eq!(unnamed_start_errors(&found, &listed), Vec::<String>::new());
        assert_eq!(
            unnamed_start_errors(&found, &listed[..1]),
            [
                "libs/crowbar-vendor-apps/src/step.rs: code outside a function starts a program that no string names: give the start a string, a constant, or a parameter that every caller gives one, or add `(\"libs/crowbar-vendor-apps/src/step.rs\", \"\", …)` to PROGRAMS_NAMED_AS_THEY_RUN with where the name comes from",
                "libs/crowbar-vendor-apps/src/step.rs: `run` starts a program that no string names: give the start a string, a constant, or a parameter that every caller gives one, or add `(\"libs/crowbar-vendor-apps/src/step.rs\", \"run\", …)` to PROGRAMS_NAMED_AS_THEY_RUN with where the name comes from",
            ]
        );
        let stale = [listed[0], listed[1], listed[2], ("lever/src/acp/mod.rs", "stub", " ")];
        assert_eq!(
            unnamed_start_errors(&found, &stale),
            [
                "PROGRAMS_NAMED_AS_THEY_RUN lists `stub` of `lever/src/acp/mod.rs` with no reason: say where the program's name comes from",
                "PROGRAMS_NAMED_AS_THEY_RUN lists `stub` of `lever/src/acp/mod.rs`, but it starts no program that no string names now: remove the entry",
            ]
        );
    }

    #[test]
    fn a_bus_name_on_its_way_to_its_owner_is_let_be_where_it_is_still_spelled() {
        let owners: [(&str, &[&str]); 1] = [("org.a11y.Bus", &["libs/crowbar-protocol"])];
        let files = [
            (
                "libs/crowbar-protocol/src/buses.rs".to_owned(),
                "pub const ACCESSIBILITY_BUS: &str = \"org.a11y.Bus\";\n".to_owned(),
            ),
            (
                "base/launcher/src/accessibility_bus.rs".to_owned(),
                concat!(
                    "//! Owns `org.a11y.Bus` on the session bus.\n",
                    "fn owned() -> [&'static str; 2] { [\"org.a11y.Bus\", \"org.a11y.Status\"] }\n",
                    "fn taken() -> &'static str { crowbar_protocol::buses::ACCESSIBILITY_BUS }\n",
                    "const OTHERS: [&str; 3] = [\"org.a11y.Buses\", \"/org/a11y/bus\", \"org.a11y.atspi.Registry\"];\n",
                    "#[cfg(test)]\nmod tests { const NOT_YET: &str = \"org.a11y.Bus not ready yet\"; }\n",
                )
                .to_owned(),
            ),
            (
                "lever/src/tree/dbus.rs".to_owned(),
                "fn address() -> &'static str { \"org.a11y.Bus.GetAddress\" }\n".to_owned(),
            ),
        ];
        let spelled = || outside_interfaces_spelled_outside_their_owners(&read_code(&files), &owners);
        assert_eq!(
            outside_name_errors(spelled(), &[], &[]),
            [
                "base/launcher/src/accessibility_bus.rs: `org.a11y.Bus` is driven by `libs/crowbar-protocol` alone; ask for what it does there and do not spell it again: \"org.a11y.Bus\"",
                "lever/src/tree/dbus.rs: `org.a11y.Bus` is driven by `libs/crowbar-protocol` alone; ask for what it does there and do not spell it again: \"org.a11y.Bus.GetAddress\"",
            ]
        );

        let still = [
            ("base/launcher/src/accessibility_bus.rs", "org.a11y.Bus"),
            ("lever/src/tree/dbus.rs", "org.a11y.Bus.GetAddress"),
        ];
        assert_eq!(outside_name_errors(spelled(), &[], &still), Vec::<String>::new());
        assert_eq!(outside_name_errors(spelled(), &[], &still[..1]).len(), 1);

        let moved = outside_interfaces_spelled_outside_their_owners(&read_code(&files[..2]), &owners);
        assert_eq!(
            outside_name_errors(moved, &[], &still),
            [
                "OUTSIDE_NAMES_STILL_SPELLED lists \"org.a11y.Bus.GetAddress\" in `lever/src/tree/dbus.rs`, but the file no longer names an outside interface there: remove the entry"
            ]
        );
    }

    #[test]
    fn a_settings_file_is_named_in_one_crate_and_nowhere_else() {
        let owners = [("active.json", "libs/crowbar-theme")];
        let files = [
            (
                "libs/crowbar-theme/src/store.rs".to_owned(),
                "pub const ACTIVE_FILE_NAME: &str = \"active.json\";\n".to_owned(),
            ),
            (
                "apps/shell/src/theme.rs".to_owned(),
                concat!(
                    "// reads active.json\n",
                    "fn path() -> PathBuf { config(crowbar_theme::store::ACTIVE_FILE_NAME) }\n",
                    "const NOTE: &str = \"saved in active.json, beside the theme\";\n",
                    "#[cfg(test)]\nmod tests { const FILE: &str = \"active.json\"; }\n",
                )
                .to_owned(),
            ),
            (
                "apps/shell/src/main.rs".to_owned(),
                "mod theme;\n#[cfg(test)]\nmod tests;\n".to_owned(),
            ),
            (
                "apps/shell/src/tests.rs".to_owned(),
                "const FILE: &str = \"active.json\";\n".to_owned(),
            ),
        ];
        assert_eq!(settings_file_name_errors(&files, &owners), Vec::<String>::new());

        let spelled_again = [(
            "base/portal/src/appearance.rs".to_owned(),
            "fn path(dir: &Path) -> PathBuf { dir.join(\"active.json\") }\nconst RAW: &str = r#\"active.json\"#;\n"
                .to_owned(),
        )];
        let errors = settings_file_name_errors(&spelled_again, &owners);
        assert_eq!(errors.len(), 1, "{errors:?}");

        assert!(
            errors[0].starts_with("base/portal/src/appearance.rs: `active.json` is named by `libs/crowbar-theme`"),
            "{errors:?}"
        );

        let under_a_folder = [(
            "apps/files/src/state.rs".to_owned(),
            "const SAVED: &str = \".config/crowbaros/active.json\";\nconst OTHER: &str = \"my-active.json\";\n"
                .to_owned(),
        )];
        let errors = settings_file_name_errors(&under_a_folder, &owners);
        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    #[test]
    fn words_that_carry_a_meaning_between_programs_are_written_in_one_crate() {
        let owners = [("at Fulcrum's ask", "libs/crowbar-ipc")];
        let files = [
            (
                "libs/crowbar-ipc/src/root_helper/ask.rs".to_owned(),
                "const REFUSED: &str = \"Refused at Fulcrum's ask\";\n".to_owned(),
            ),
            (
                "apps/monitor/src/services.rs".to_owned(),
                "/// Waits for the person's yes at Fulcrum's ask.\nfn run() {}\n#[cfg(test)]\nmod tests { const NO: &str = \"Refused at Fulcrum's ask.\"; }\n"
                    .to_owned(),
            ),
        ];
        assert_eq!(phrase_errors(&files, &owners), Vec::<String>::new());

        let matched_by_hand = [(
            "lever/src/service/root_asks.rs".to_owned(),
            "fn refused(message: &str) -> bool { message.starts_with(\"Refused at Fulcrum's ask\") }\n".to_owned(),
        )];
        let errors = phrase_errors(&matched_by_hand, &owners);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("lever/src/service/root_asks.rs: the words `at Fulcrum's ask`"),
            "{errors:?}"
        );
    }

    #[test]
    fn an_environment_name_with_one_owner_is_matched_as_a_whole_word() {
        let name = "CLAUDE_CONFIG_DIR";
        for spells_it in [
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CONFIG_DIR={dir}",
            "set CLAUDE_CONFIG_DIR, then run it",
            "$CLAUDE_CONFIG_DIR/settings.json",
            "MY_CLAUDE_CONFIG_DIR or CLAUDE_CONFIG_DIR",
        ] {
            assert!(names_as_a_whole_word(spells_it, name), "{spells_it}");
        }
        for spells_another in [
            "MY_CLAUDE_CONFIG_DIR",
            "CLAUDE_CONFIG_DIR_OLD",
            "CLAUDE_CONFIG_DIRS",
            "XCLAUDE_CONFIG_DIR2",
            "claude_config_dir",
            "CLAUDE_CONFIG",
            "",
        ] {
            assert!(!names_as_a_whole_word(spells_another, name), "{spells_another}");
        }
    }

    #[test]
    fn a_harness_program_and_its_environment_names_are_named_in_one_crate() {
        let programs = [("/usr/local/bin/opencode", "libs/crowbar-protocol")];
        let environment = [
            ("CLAUDE_CONFIG_DIR", "libs/crowbar-protocol"),
            ("OPENCODE_CONFIG_DIR", "libs/crowbar-protocol"),
        ];
        let errors = |files: &[(String, String)]| {
            let files = read_code(files);
            let mut spelled = names_spelled_outside_their_owner(&files, &programs);
            spelled.extend(environment_names_spelled_outside_their_owner(&files, &environment));
            still_spelled_errors(&spelled, &[])
        };
        let taken_from_the_owner = [
            (
                "libs/crowbar-protocol/src/lever/harness.rs".to_owned(),
                concat!(
                    "pub const DEFAULT_OPENCODE_PROGRAM: &str = \"/usr/local/bin/opencode\";\n",
                    "pub const CLAUDE_CONFIG_DIR_ENV: &str = \"CLAUDE_CONFIG_DIR\";\n",
                    "pub const OPENCODE_CONFIG_DIR_ENV: &str = \"OPENCODE_CONFIG_DIR\";\n",
                )
                .to_owned(),
            ),
            (
                "lever/src/factory.rs".to_owned(),
                concat!(
                    "// by default /usr/local/bin/opencode, with CLAUDE_CONFIG_DIR set\n",
                    "fn program() -> String { DEFAULT_OPENCODE_PROGRAM.into() }\n",
                    "const NEXT: &str = \"/usr/local/bin/opencode-next\";\n",
                    "const OURS: &str = \"CROWBAR_CLAUDE_CONFIG_DIR\";\n",
                    "#[cfg(test)]\nmod tests {\n",
                    "    const PROGRAM: &str = \"/usr/local/bin/opencode\";\n",
                    "    const HOME: &str = \"OPENCODE_CONFIG_DIR\";\n",
                    "}\n",
                )
                .to_owned(),
            ),
        ];
        assert_eq!(errors(&taken_from_the_owner), Vec::<String>::new());

        let spelled_again = [(
            "lever/client/src/onboarding.rs".to_owned(),
            concat!(
                "fn program() -> String { \"/usr/local/bin/opencode\".into() }\n",
                "fn home(dir: &str) -> String { format!(\"OPENCODE_CONFIG_DIR={dir}\") }\n",
                "fn set() -> bool { std::env::var_os(\"CLAUDE_CONFIG_DIR\").is_some() }\n",
            )
            .to_owned(),
        )];
        assert_eq!(
            errors(&spelled_again),
            [
                "lever/client/src/onboarding.rs: `/usr/local/bin/opencode` is named by `libs/crowbar-protocol`; take the name from there and do not spell it again: \"/usr/local/bin/opencode\"",
                "lever/client/src/onboarding.rs: `CLAUDE_CONFIG_DIR` is named by `libs/crowbar-protocol`; take the name from there and do not spell it again: \"CLAUDE_CONFIG_DIR\"",
                "lever/client/src/onboarding.rs: `OPENCODE_CONFIG_DIR` is named by `libs/crowbar-protocol`; take the name from there and do not spell it again: \"OPENCODE_CONFIG_DIR={dir}\"",
            ]
        );
    }

    #[test]
    fn code_with_owners_is_written_in_their_crates_and_nowhere_else() {
        let owners: [(&str, &[&str], &str); 1] = [(
            "ServerMessage::Reply(",
            &["libs/crowbar-protocol", "lever"],
            "ask `crowbar-protocol` for the reply",
        )];
        let files = [
            (
                "libs/crowbar-protocol/src/lever/read.rs".to_owned(),
                "fn reply(message: ServerMessage) -> Option<Reply> { match message { ServerMessage::Reply(reply) => Some(reply), _ => None } }\n"
                    .to_owned(),
            ),
            (
                "lever/src/service/socket.rs".to_owned(),
                "fn frame(reply: Reply) -> Vec<u8> { encode_frame(&ServerMessage::Reply(reply)) }\n".to_owned(),
            ),
            (
                "apps/shell/src/agent/transport.rs".to_owned(),
                concat!(
                    "// matches ServerMessage::Reply(reply)\n",
                    "const NOTE: &str = \"ServerMessage::Reply(\";\n",
                    "fn status(stream: &mut Stream) -> Status { read_reply(stream).into() }\n",
                    "fn is_event(message: &ServerMessage) -> bool { matches!(message, ServerMessage::Event(_)) }\n",
                    "fn other(message: Message) -> bool { matches!(message, Message::Reply(_) | ServerMessage::Replied(_)) }\n",
                    "#[cfg(test)]\nmod tests {\n    fn canned() -> ServerMessage { ServerMessage::Reply(Reply::Ok) }\n}\n",
                )
                .to_owned(),
            ),
            (
                "apps/shell/src/main.rs".to_owned(),
                "mod agent;\n#[cfg(test)]\nmod checks;\n".to_owned(),
            ),
            (
                "apps/shell/src/checks.rs".to_owned(),
                "fn canned() -> ServerMessage { ServerMessage::Reply(Reply::Ok) }\n".to_owned(),
            ),
        ];
        assert_eq!(
            code_owner_errors(&read_code(&files), &owners, &[]),
            Vec::<String>::new()
        );

        let mut sorted_by_hand = files.to_vec();
        sorted_by_hand.push((
            "lever/client/src/connection.rs".to_owned(),
            "fn wait(&mut self) -> Reply { loop { if let ServerMessage::Reply(reply) = self.read() { return reply; } } }\n"
                .to_owned(),
        ));
        sorted_by_hand.push((
            "apps/lever-settings/src/backend.rs".to_owned(),
            "fn sorted(message: lever::ServerMessage) {\n    if let lever::ServerMessage :: Reply (reply) = message { keep(reply); }\n}\n"
                .to_owned(),
        ));
        let all = read_code(&sorted_by_hand);
        assert_eq!(
            code_owner_errors(&all, &owners, &[]),
            [
                "apps/lever-settings/src/backend.rs: `ServerMessage::Reply(` is written by `libs/crowbar-protocol` and `lever` alone: ask `crowbar-protocol` for the reply",
                "lever/client/src/connection.rs: `ServerMessage::Reply(` is written by `libs/crowbar-protocol` and `lever` alone: ask `crowbar-protocol` for the reply",
            ]
        );

        let still = [
            ("apps/lever-settings/src/backend.rs", "ServerMessage::Reply("),
            ("lever/client/src/connection.rs", "ServerMessage::Reply("),
        ];
        assert_eq!(code_owner_errors(&all, &owners, &still), Vec::<String>::new());
        assert_eq!(
            code_owner_errors(&all, &owners, &still[..1]),
            [
                "lever/client/src/connection.rs: `ServerMessage::Reply(` is written by `libs/crowbar-protocol` and `lever` alone: ask `crowbar-protocol` for the reply"
            ]
        );
        let remaining = read_code(&sorted_by_hand[..6]);
        assert_eq!(
            code_owner_errors(&remaining, &owners, &still),
            [
                "STILL_WRITTEN lists `apps/lever-settings/src/backend.rs` for `ServerMessage::Reply(`, but the file no longer writes it: remove the entry"
            ]
        );
        let moved = [still[1], ("lever/src/service/socket.rs", "ServerMessage::Reply(")];
        assert_eq!(
            code_owner_errors(&remaining, &owners, &moved),
            [
                "STILL_WRITTEN lists `lever/src/service/socket.rs` for `ServerMessage::Reply(`, but the file no longer writes it: remove the entry"
            ]
        );
    }

    #[test]
    fn a_crate_holds_unsafe_code_only_in_the_files_named_for_it() {
        let files = [
            (
                "apps/viewer/src/pdf.rs".to_owned(),
                "fn run() { unsafe { limit() } }\n".to_owned(),
            ),
            (
                "apps/viewer/src/page.rs".to_owned(),
                "// unsafe\nconst NOTE: &str = \"unsafe\";\nfn draw() {}\n".to_owned(),
            ),
            (
                "apps/monitor/src/system.rs".to_owned(),
                "fn uid() -> u32 { 0 }\n#[cfg(test)]\nmod tests { fn t() { unsafe { libc::getuid() }; } }\n".to_owned(),
            ),
            (
                "apps/monitor/src/main.rs".to_owned(),
                "mod system;\n#[cfg(test)]\nmod tests;\n".to_owned(),
            ),
            (
                "apps/monitor/src/tests.rs".to_owned(),
                "fn t() { unsafe { libc::getuid() }; }\n".to_owned(),
            ),
        ];
        let named = [("apps/viewer/src/pdf.rs", "the child's limits are set before it runs")];
        assert_eq!(unsafe_code_errors(&files, &named), Vec::<String>::new());

        let errors = unsafe_code_errors(&files, &[]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("apps/viewer/src/pdf.rs: a crate holds `unsafe` code only"),
            "{errors:?}"
        );

        let stale = [named[0], ("apps/viewer/src/page.rs", "it once mapped a file")];
        let errors = unsafe_code_errors(&files, &stale);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("`apps/viewer/src/page.rs`") && errors[0].contains("remove the entry"),
            "{errors:?}"
        );
    }

    #[test]
    fn a_build_script_is_read_with_the_sources_it_is_compiled_beside() {
        let root = std::env::temp_dir().join(format!("xtask-build-script-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| -> PathBuf {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        };
        let manifests = [
            write("libs/probe/Cargo.toml", "[package]\nname = \"probe\"\n"),
            write("libs/plain/Cargo.toml", "[package]\nname = \"plain\"\n"),
        ];
        write("libs/probe/src/lib.rs", "pub fn run() {}\n");
        write("libs/probe/build.rs", "fn main() { unsafe { probe() } }\n");
        write("libs/probe/tests/build.rs", "fn t() { unsafe { probe() } }\n");
        write("libs/probe/src/build.rs", "pub fn plan() {}\n");
        write("libs/plain/src/lib.rs", "pub fn run() {}\n");
        write(
            "libs/plain/build.rs",
            "fn main() { println!(\"cargo::rerun-if-changed=build.rs\"); }\n",
        );
        write("libs/build.rs", "fn main() { unsafe { probe() } }\n");

        let mut files = Vec::new();
        for manifest in &manifests {
            read_member_sources(&root, manifest, &mut files).unwrap();
        }
        let _ = fs::remove_dir_all(&root);
        let mut files: Vec<(String, String)> = files
            .into_iter()
            .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
            .collect();
        files.sort();
        let read: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(
            read,
            [
                "libs/plain/build.rs",
                "libs/plain/src/lib.rs",
                "libs/probe/build.rs",
                "libs/probe/src/build.rs",
                "libs/probe/src/lib.rs",
            ]
        );

        let errors = unsafe_code_errors(&files, &[]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("libs/probe/build.rs: a crate holds `unsafe` code only"),
            "{errors:?}"
        );
        let named = [(
            "libs/probe/build.rs",
            "the library it links is probed through its C interface",
        )];
        assert_eq!(unsafe_code_errors(&files, &named), Vec::<String>::new());
    }

    #[test]
    fn an_entry_that_names_a_directory_stands_for_the_files_inside_it() {
        let files = [
            (
                "compositor/sys/src/drm.rs".to_owned(),
                "fn mode() { unsafe { ioctl() } }\n".to_owned(),
            ),
            (
                "compositor/sys/src/gles/frame.rs".to_owned(),
                "fn draw() { unsafe { clear() } }\n".to_owned(),
            ),
            (
                "compositor/sys/src-old/drm.rs".to_owned(),
                "fn mode() { unsafe { ioctl() } }\n".to_owned(),
            ),
            (
                "compositor/src/state.rs".to_owned(),
                "fn run() { unsafe { ioctl() } }\n".to_owned(),
            ),
        ];
        let bindings = ("compositor/sys/src", "the bindings are all this crate is");
        let errors = unsafe_code_errors(&files, &[bindings]);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].starts_with("compositor/src/state.rs: "), "{errors:?}");
        assert!(errors[1].starts_with("compositor/sys/src-old/drm.rs: "), "{errors:?}");

        let stale = [bindings, ("lever/src/sys", "it once held the system calls")];
        let errors = unsafe_code_errors(&files[..2], &stale);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("`lever/src/sys`") && errors[0].contains("remove the entry"),
            "{errors:?}"
        );
    }

    #[test]
    fn a_runtime_path_or_an_environment_name_is_spelled_in_one_crate() {
        let files = [
            (
                "libs/crowbar-ipc/src/settings_bridge.rs".to_owned(),
                concat!(
                    "pub const SOCKET_ENV: &str = \"CROWBAR_DISPLAY_SOCKET\";\n",
                    "pub const DEFAULT_SOCKET_PATH: &str = \"/run/crowbar-displays/socket\";\n",
                    "pub const TOP: &str = \"/run/crowbar-storage/top\";\n",
                    "const AGAIN: &str = \"CROWBAR_DISPLAY_SOCKET\";\n",
                )
                .to_owned(),
            ),
            (
                "libs/crowbar-ipc/src/peer.rs".to_owned(),
                "const SAME_CRATE: &str = \"/run/crowbar-displays/socket\";\n".to_owned(),
            ),
            (
                "base/helpers/src/main.rs".to_owned(),
                concat!(
                    "mod displays;\n#[cfg(test)]\nmod checks;\n",
                    "// reads CROWBAR_DISPLAY_SOCKET, by default /run/crowbar-displays/socket\n",
                    "const HELP: &str = \"set CROWBAR_DISPLAY_SOCKET to the socket\";\n",
                    "const OTHER: &str = \"/var/run/crowbar-displays/socket\";\n",
                    "const LOWER: &str = \"CROWBAR_display\";\n",
                    "const BARE: &str = \"CROWBAR_\";\n",
                    "const OWN: &str = \"CROWBAR_HELPERS_LOG\";\n",
                    "#[cfg(test)]\nmod tests { const ENV: &str = \"CROWBAR_DISPLAY_SOCKET\"; }\n",
                )
                .to_owned(),
            ),
            (
                "base/helpers/src/checks.rs".to_owned(),
                "const TOP: &str = \"/run/crowbar-storage/top\";\n".to_owned(),
            ),
        ];
        assert_eq!(runtime_name_errors(&read_code(&files), &[]), Vec::<String>::new());

        let mut spelled_again = files.to_vec();
        spelled_again.push((
            "base/helpers/src/displays.rs".to_owned(),
            "const ENV: &str = \"CROWBAR_DISPLAY_SOCKET\";\nconst TOP: &str = r\"/run/crowbar-storage/top\";\n"
                .to_owned(),
        ));
        spelled_again.push((
            "lever/client/src/main.rs".to_owned(),
            "const ENV: &str = \"CROWBAR_DISPLAY_SOCKET\";\n".to_owned(),
        ));
        assert_eq!(
            runtime_name_errors(&read_code(&spelled_again), &[]),
            [
                "`/run/crowbar-storage/top` is spelled in `base/helpers` and `libs/crowbar-ipc`: a runtime path or an environment name is spelled in one crate, and the others take it from there",
                "`CROWBAR_DISPLAY_SOCKET` is spelled in `base/helpers` and `lever/client` and `libs/crowbar-ipc`: a runtime path or an environment name is spelled in one crate, and the others take it from there",
            ]
        );
    }

    #[test]
    fn a_name_let_be_spelled_twice_leaves_the_list_once_one_crate_spells_it() {
        let twice = [
            (
                "libs/crowbar-ipc/src/root_helper.rs".to_owned(),
                "pub const ENV_THREAD_ID: &str = \"CROWBAR_THREAD_ID\";\n".to_owned(),
            ),
            (
                "libs/crowbar-actions/src/windows.rs".to_owned(),
                "const THREAD: &str = \"CROWBAR_THREAD_ID\";\n".to_owned(),
            ),
        ];
        let both = read_code(&twice);
        assert_eq!(runtime_name_errors(&both, &["CROWBAR_THREAD_ID"]), Vec::<String>::new());
        assert_eq!(runtime_name_errors(&both, &[]).len(), 1);

        for remaining in [&twice[..1], &[]] {
            assert_eq!(
                runtime_name_errors(&read_code(remaining), &["CROWBAR_THREAD_ID"]),
                [
                    "RUNTIME_NAMES_SPELLED_TWICE lists `CROWBAR_THREAD_ID`, but two crates no longer spell it: remove the entry"
                ]
            );
        }
    }

    #[test]
    fn a_file_is_test_code_by_how_it_is_declared_and_not_by_its_name() {
        let spelled = "const FILE: &str = \"active.json\";\nconst NO: &str = \"Refused at Fulcrum's ask\";\nfn t() { unsafe { libc::getuid() }; }\n";
        let files = |declaration: &str| {
            [
                ("apps/shell/src/main.rs".to_owned(), declaration.to_owned()),
                ("apps/shell/src/tree_tests.rs".to_owned(), spelled.to_owned()),
                ("apps/shell/src/tests.rs".to_owned(), spelled.to_owned()),
            ]
        };
        let names = [("active.json", "libs/crowbar-theme")];
        let phrases = [("at Fulcrum's ask", "libs/crowbar-ipc")];

        let declared_for_tests = files("#[cfg(test)]\nmod tree_tests;\n#[cfg(test)]\nmod tests;\n");
        assert_eq!(unsafe_code_errors(&declared_for_tests, &[]), Vec::<String>::new());
        assert_eq!(
            settings_file_name_errors(&declared_for_tests, &names),
            Vec::<String>::new()
        );
        assert_eq!(phrase_errors(&declared_for_tests, &phrases), Vec::<String>::new());

        let declared_for_every_build = files("mod tree_tests;\nmod tests;\n");
        for errors in [
            unsafe_code_errors(&declared_for_every_build, &[]),
            settings_file_name_errors(&declared_for_every_build, &names),
            phrase_errors(&declared_for_every_build, &phrases),
        ] {
            assert_eq!(errors.len(), 2, "{errors:?}");
            assert!(errors[0].starts_with("apps/shell/src/tests.rs: "), "{errors:?}");
            assert!(errors[1].starts_with("apps/shell/src/tree_tests.rs: "), "{errors:?}");
        }
    }
}
