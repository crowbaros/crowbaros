use super::Backend;
use crate::snapshots::Change;
use crowbar_ipc::root_helper::{
    ARG_LABEL, ARG_NAME, ARG_PACKAGES, ARG_SYNC, CORES_DIR, CORES_IN_HOME, MAX_COMMAND_ARG_BYTES, MAX_COMMAND_ARGS,
    MAX_PACKAGES_PER_ACT, RootAct, RootAction, RootErrorCode, SERVICE_DIR, SnapshotChange, core_program,
    is_valid_service_name, is_valid_snapshot_label, is_valid_xbps_package_name, service_act_refusal,
};
pub(super) use crowbar_ipc::root_helper::{PowerAct, ServiceAct};
use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

/// Where a root command named without a `/` is looked for, in order. The ask
/// shows the path it was found at.
const ROOT_COMMAND_PATH: &[&str] = &[
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];
/// How long a service act may run. `sv` gives up on its own after seven
/// seconds, but first waits, with no limit, on a service's own `check`
/// program; one that hangs would hold the act lock, and every act as root
/// with it. Past this, `sv`'s process group is ended.
pub(super) const SERVICE_ACT_DEADLINE: Duration = Duration::from_secs(30);

/// One validated, canonical mutating act the root helper knows how to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ResolvedAct {
    Software(SoftwareAct),
    Power(PowerAct),
    Snapshots(SnapshotAct),
    /// A runit service in [`SERVICE_DIR`] started, stopped, or restarted.
    Service {
        verb: ServiceAct,
        name: String,
    },
    /// An explicit root command: the absolute program it runs, its arguments,
    /// and its working directory. Never a shell string.
    Command {
        program: String,
        args: Vec<String>,
        cwd: String,
    },
    /// A core in [`CORES_DIR`] copied to the person.
    Core(CoreAct),
}

/// A core the person asked for: its name, the program that dumped it, and,
/// once [`against_the_system`] has found it, its size and where the
/// person's copy goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CoreAct {
    pub(super) name: String,
    pub(super) program: String,
    pub(super) bytes: u64,
    pub(super) copy: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SoftwareAct {
    Install { packages: Vec<String>, sync: bool },
    Remove { packages: Vec<String> },
    Update,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SnapshotAct {
    Create { label: String },
    Restore { label: String },
}

impl SnapshotAct {
    /// The change to Base's snapshot store this act makes.
    pub(super) fn change(&self) -> Change {
        match self {
            Self::Create { .. } => Change::Create,
            Self::Restore { .. } => Change::Restore,
        }
    }

    pub(super) fn label(&self) -> &str {
        match self {
            Self::Create { label } | Self::Restore { label } => label,
        }
    }

    /// What the root helper answers once the change is made.
    pub(super) fn result(&self) -> SnapshotChange {
        SnapshotChange {
            action: match self {
                Self::Create { .. } => RootAction::SnapshotsCreate.act().into(),
                Self::Restore { .. } => RootAction::SnapshotsRestore.act().into(),
            },
            label: self.label().to_string(),
        }
    }
}

impl ResolvedAct {
    /// Exact executable path and argv spawned as root on yes, or `None` for a
    /// snapshot change, which the root helper makes itself, or a core's copy,
    /// which the person's account makes.
    pub(super) fn command_spec(&self) -> Option<(String, Vec<String>)> {
        let (program, args) = match self {
            Self::Software(SoftwareAct::Install { packages, sync }) => {
                let mut args = Vec::with_capacity(packages.len() + 2);
                args.push(if *sync { "-Sy".into() } else { "-y".into() });
                args.push("--".into());
                args.extend(packages.iter().cloned());
                ("/usr/bin/xbps-install", args)
            }
            Self::Command { program, args, .. } => return Some((program.clone(), args.clone())),
            Self::Software(SoftwareAct::Remove { packages }) => {
                let mut args = Vec::with_capacity(packages.len() + 2);
                args.push("-Ry".into());
                args.push("--".into());
                args.extend(packages.iter().cloned());
                ("/usr/bin/xbps-remove", args)
            }
            Self::Software(SoftwareAct::Update) => ("/usr/bin/xbps-install", vec!["-Suy".into()]),
            Self::Power(act) => (act.program(), Vec::new()),
            // sv waits up to 7s for the service to reach its target state and exits nonzero otherwise.
            Self::Service { verb, name } => ("/usr/bin/sv", vec![verb.name().into(), format!("{SERVICE_DIR}/{name}")]),
            Self::Snapshots(_) | Self::Core(_) => return None,
        };
        Some((program.to_string(), args))
    }

    /// How long the act may run before its process group is ended: a
    /// service act's `sv` may hang on the service's own `check` program.
    pub(super) fn deadline(&self) -> Option<Duration> {
        matches!(self, Self::Service { .. }).then_some(SERVICE_ACT_DEADLINE)
    }

    /// Whether the act's program leads a process group of its own: an
    /// explicit command, which a Stop ends with what it began in that group,
    /// and a service act, which its deadline ends with the `check` program
    /// under it. A Stop lets a service act finish.
    pub(super) fn leads_own_group(&self) -> bool {
        matches!(self, Self::Command { .. } | Self::Service { .. })
    }

    pub(super) fn audit_label(&self) -> &'static str {
        match self {
            Self::Software(SoftwareAct::Install { .. }) => "act:software.install",
            Self::Software(SoftwareAct::Remove { .. }) => "act:software.remove",
            Self::Software(SoftwareAct::Update) => "act:software.update",
            Self::Power(PowerAct::Restart) => "act:power.restart",
            Self::Power(PowerAct::Off) => "act:power.off",
            Self::Power(PowerAct::Sleep) => "act:power.sleep",
            Self::Snapshots(SnapshotAct::Create { .. }) => "act:snapshots.create",
            Self::Snapshots(SnapshotAct::Restore { .. }) => "act:snapshots.restore",
            Self::Service { verb, .. } => match verb {
                ServiceAct::Start => "act:services.start",
                ServiceAct::Stop => "act:services.stop",
                ServiceAct::Restart => "act:services.restart",
            },
            Self::Command { .. } => "act:command",
            Self::Core(_) => "act:diagnostics.core",
        }
    }

    /// Canonical, human-readable lines describing this exact act and its command.
    fn canonical_lines(&self) -> Vec<String> {
        let command = self.command_spec().map_or_default(|(program, args)| {
            std::iter::once(program)
                .chain(args)
                .map(|word| quote_word(&word))
                .collect::<Vec<_>>()
                .join(" ")
        });
        match self {
            Self::Command { cwd, .. } => vec![format!("command: {command}"), format!("in: {}", quote_word(cwd))],
            Self::Software(SoftwareAct::Install { packages, .. }) => vec![
                "action: software install".into(),
                format!("packages: {}", packages.join(" ")),
                format!("command: {command}"),
            ],
            Self::Software(SoftwareAct::Remove { packages }) => vec![
                "action: software remove".into(),
                format!("packages: {}", packages.join(" ")),
                format!("command: {command}"),
            ],
            Self::Software(SoftwareAct::Update) => {
                vec!["action: software update".into(), format!("command: {command}")]
            }
            Self::Power(PowerAct::Restart) => vec![
                "action: power restart".into(),
                "effect: the machine restarts now, and apps close without saving".into(),
                format!("command: {command}"),
            ],
            Self::Power(PowerAct::Off) => vec![
                "action: power off".into(),
                "effect: the machine powers off now, and apps close without saving".into(),
                format!("command: {command}"),
            ],
            Self::Power(PowerAct::Sleep) => vec![
                "action: power sleep".into(),
                "effect: the desktop locks and the machine sleeps".into(),
                format!("command: {command}"),
            ],
            Self::Snapshots(SnapshotAct::Create { label }) => vec![
                "action: snapshots create".into(),
                format!("label: {label}"),
                "effect: a read-only snapshot of the system files; home is not in it".into(),
            ],
            Self::Snapshots(SnapshotAct::Restore { label }) => vec![
                "action: snapshots restore".into(),
                format!("label: {label}"),
                "effect: the system files return to this snapshot at the next boot; home stays as it is".into(),
            ],
            Self::Service { verb, name } => vec![
                format!("action: services {}", verb.name()),
                format!("service: {name}"),
                match verb {
                    ServiceAct::Start => "effect: runit starts the service".into(),
                    ServiceAct::Stop => {
                        "effect: the service stops until it is started again or the machine restarts".into()
                    }
                    ServiceAct::Restart => "effect: the service stops and starts again".into(),
                },
                format!("command: {command}"),
            ],
            Self::Core(core) => vec![
                "action: diagnostics core".into(),
                format!("core: {}", core.name),
                format!("program: {}", core.program),
                format!("size: {}", size_words(core.bytes)),
                format!("copy: {}, which programs running as you can read, the Agent among them", quote_word(&core.copy)),
                "effect: a core holds what its program held: one of the shell, the unlock helper, or the root helper may hold your password, and one of Lever, a harness, or the keyring's daemon values from the keyring".into(),
            ],
        }
    }

    /// Validates a [`RootAct`] into a [`ResolvedAct`], or returns an error before
    /// any ask is raised.
    pub(super) fn resolve(act: &RootAct, needs_index: &dyn Fn() -> bool) -> Result<Self, (RootErrorCode, String)> {
        let (thing, act, args) = match act {
            RootAct::Action { thing, act, args } => (thing, act, args),
            RootAct::Command { argv, cwd } => return resolve_command(argv, cwd),
        };
        match RootAction::named(thing, act) {
            Some(RootAction::SoftwareInstall) => {
                let obj = args.as_object().ok_or_else(|| {
                    (
                        RootErrorCode::InvalidInput,
                        "Action 'software install' requires a JSON object of arguments.".into(),
                    )
                })?;
                for key in obj.keys() {
                    if !matches!(key.as_str(), ARG_PACKAGES | ARG_SYNC) {
                        return Err((
                            RootErrorCode::InvalidInput,
                            format!("Action 'software install' does not accept argument '{key}'."),
                        ));
                    }
                }
                let packages = parse_package_list(obj.get(ARG_PACKAGES), "software install")?;
                let sync = match obj.get(ARG_SYNC) {
                    None => needs_index(),
                    Some(Value::Bool(b)) => *b,
                    Some(_) => {
                        return Err((
                            RootErrorCode::InvalidInput,
                            format!("Argument '{ARG_SYNC}' for 'software install' must be a boolean."),
                        ));
                    }
                };
                Ok(Self::Software(SoftwareAct::Install { packages, sync }))
            }
            Some(RootAction::SoftwareRemove) => {
                let obj = args.as_object().ok_or_else(|| {
                    (
                        RootErrorCode::InvalidInput,
                        "Action 'software remove' requires a JSON object of arguments.".into(),
                    )
                })?;
                for key in obj.keys() {
                    if key != ARG_PACKAGES {
                        return Err((
                            RootErrorCode::InvalidInput,
                            format!("Action 'software remove' does not accept argument '{key}'."),
                        ));
                    }
                }
                let packages = parse_package_list(obj.get(ARG_PACKAGES), "software remove")?;
                Ok(Self::Software(SoftwareAct::Remove { packages }))
            }
            Some(RootAction::SoftwareUpdate) => {
                if !no_arguments(args) {
                    return Err((
                        RootErrorCode::InvalidInput,
                        "Action 'software update' takes no arguments.".into(),
                    ));
                }
                Ok(Self::Software(SoftwareAct::Update))
            }
            Some(RootAction::Power(power)) => {
                if !no_arguments(args) {
                    return Err((
                        RootErrorCode::InvalidInput,
                        format!("Action 'power {act}' takes no arguments."),
                    ));
                }
                Ok(Self::Power(power))
            }
            Some(RootAction::SnapshotsCreate) => {
                let label = parse_snapshot_label(args, act)?;
                Ok(Self::Snapshots(SnapshotAct::Create { label }))
            }
            Some(RootAction::SnapshotsRestore) => {
                let label = parse_snapshot_label(args, act)?;
                Ok(Self::Snapshots(SnapshotAct::Restore { label }))
            }
            Some(RootAction::Service(verb)) => {
                let name = parse_service_name(args, act)?;
                if let Some(reason) = service_act_refusal(act, &name) {
                    return Err((RootErrorCode::PermissionDenied, reason));
                }
                Ok(Self::Service { verb, name })
            }
            Some(RootAction::DiagnosticsCore) => {
                let (name, program) = parse_core_name(args)?;
                Ok(Self::Core(CoreAct {
                    name,
                    program,
                    bytes: 0,
                    copy: String::new(),
                }))
            }
            Some(RootAction::SnapshotsList) | None => Err((
                RootErrorCode::PermissionDenied,
                format!(
                    "The root helper does not carry out system-changing or unsupported action '{thing} {act}' yet; only read-only root queries and the software, power, snapshot, service, and diagnostics actions are allowed."
                ),
            )),
        }
    }
}

/// A size as the ask gives it: in the largest of bytes, KiB, MiB, or GiB
/// that keeps it at 1 or more, with the exact count of bytes beside it.
fn size_words(bytes: u64) -> String {
    const UNITS: [(&str, u64); 3] = [("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)];
    UNITS.iter().find(|(_, size)| bytes >= *size).map_or_else(
        || format!("{bytes} bytes"),
        |(unit, size)| format!("{:.1} {unit} ({bytes} bytes)", bytes as f64 / *size as f64),
    )
}

/// Quotes one word of a command for the ask so the person sees exactly where
/// each argument begins and ends: a word of only plain characters stands as
/// it is, and any other is put in single quotes. A word holding a control
/// character or a backslash is written `$'...'`, with each of them escaped,
/// so no argument can break a line of the ask, hide in white space, or pose
/// as another field of it.
fn quote_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b));
    if plain {
        return word.to_string();
    }
    if !word.chars().any(|c| c.is_control() || c == '\\') {
        return format!("'{}'", word.replace('\'', "'\\''"));
    }
    let mut out = String::from("$'");
    for c in word.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:04X}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// Validates an explicit root command into a [`ResolvedAct::Command`]: one
/// to [`MAX_COMMAND_ARGS`] arguments with no NUL byte, a program that is an
/// absolute path or a name found on [`ROOT_COMMAND_PATH`], and an absolute
/// working directory. An absolute program or directory need not be there
/// yet: an earlier step of a list may make it, and the step that uses it
/// fails if it is not there when it runs.
fn resolve_command(argv: &[String], cwd: &str) -> Result<ResolvedAct, (RootErrorCode, String)> {
    let invalid = |message: String| (RootErrorCode::InvalidInput, message);
    let Some(first) = argv.first() else {
        return Err(invalid("A root command needs at least the program to run.".into()));
    };
    if argv.len() > MAX_COMMAND_ARGS {
        return Err(invalid(format!(
            "A root command takes at most {MAX_COMMAND_ARGS} arguments."
        )));
    }
    for word in argv.iter().map(String::as_str).chain(std::iter::once(cwd)) {
        if word.len() > MAX_COMMAND_ARG_BYTES {
            return Err(invalid(format!(
                "An argument or working directory of a root command is longer than {MAX_COMMAND_ARG_BYTES} bytes."
            )));
        }
        if word.contains('\0') {
            return Err(invalid("A root command's arguments must not hold a NUL byte.".into()));
        }
    }
    let program = if first.contains('/') {
        if !first.starts_with('/') {
            return Err(invalid(format!(
                "The program '{first}' must be an absolute path or a name with no '/'."
            )));
        }
        first.clone()
    } else if first.is_empty() || first == "." || first == ".." {
        return Err(invalid("A root command's program must be named.".into()));
    } else {
        ROOT_COMMAND_PATH
            .iter()
            .map(|dir| format!("{dir}/{first}"))
            .find(|candidate| is_executable_file(Path::new(candidate)))
            .ok_or_else(|| invalid(format!("No program named '{first}' was found to run as root.")))?
    };
    if !cwd.starts_with('/') {
        return Err(invalid(format!(
            "The working directory '{cwd}' of a root command must be an absolute path."
        )));
    }
    Ok(ResolvedAct::Command {
        program,
        args: argv[1..].to_vec(),
        cwd: cwd.to_string(),
    })
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn no_arguments(args: &Value) -> bool {
    match args {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn parse_snapshot_label(args: &Value, act: &str) -> Result<String, (RootErrorCode, String)> {
    let invalid = |message: String| (RootErrorCode::InvalidInput, message);
    let obj = args
        .as_object()
        .ok_or_else(|| invalid(format!("Action 'snapshots {act}' requires a JSON object of arguments.")))?;
    if let Some(key) = obj.keys().find(|key| *key != ARG_LABEL) {
        return Err(invalid(format!(
            "Action 'snapshots {act}' does not accept argument '{key}'."
        )));
    }
    let label = obj
        .get(ARG_LABEL)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Action 'snapshots {act}' requires a '{ARG_LABEL}' string.")))?;
    if !is_valid_snapshot_label(label) {
        return Err(invalid(format!(
            "Invalid snapshot label '{}': use 1 to 48 letters, digits, hyphens, or underscores, starting with a letter or digit.",
            label.escape_default()
        )));
    }
    Ok(label.to_string())
}

fn parse_service_name(args: &Value, act: &str) -> Result<String, (RootErrorCode, String)> {
    let invalid = |message: String| (RootErrorCode::InvalidInput, message);
    let obj = args
        .as_object()
        .ok_or_else(|| invalid(format!("Action 'services {act}' requires a JSON object of arguments.")))?;
    if let Some(key) = obj.keys().find(|key| *key != ARG_NAME) {
        return Err(invalid(format!(
            "Action 'services {act}' does not accept argument '{key}'."
        )));
    }
    let name = obj
        .get(ARG_NAME)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Action 'services {act}' requires a '{ARG_NAME}' string.")))?;
    if !is_valid_service_name(name) {
        return Err(invalid(format!(
            "Invalid service name '{}': use 1 to 64 letters, digits, dots, hyphens, underscores, or '@', starting with any of them but a dot or a hyphen.",
            name.escape_default()
        )));
    }
    Ok(name.to_string())
}

/// The core's name and the program that dumped it.
fn parse_core_name(args: &Value) -> Result<(String, String), (RootErrorCode, String)> {
    let invalid = |message: String| (RootErrorCode::InvalidInput, message);
    let obj = args
        .as_object()
        .ok_or_else(|| invalid("Action 'diagnostics core' requires a JSON object of arguments.".into()))?;
    if let Some(key) = obj.keys().find(|key| *key != ARG_NAME) {
        return Err(invalid(format!(
            "Action 'diagnostics core' does not accept argument '{key}'."
        )));
    }
    let name = obj
        .get(ARG_NAME)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Action 'diagnostics core' requires a '{ARG_NAME}' string.")))?;
    let program = core_program(name).ok_or_else(|| {
        invalid(format!(
            "Invalid core name '{}': use a name from {CORES_DIR}, core.<program>.<process>.<time>.",
            name.escape_default()
        ))
    })?;
    Ok((name.to_string(), program.to_string()))
}

/// What the system says of an act before its ask: a service act on a
/// service Base does not have, or a core Base does not have, is refused,
/// and a core is given its size and where the person's copy goes, which the
/// ask shows.
pub(super) fn against_the_system(
    act: ResolvedAct,
    backend: &dyn Backend,
) -> Result<ResolvedAct, (RootErrorCode, String)> {
    match act {
        ResolvedAct::Service { name, .. } if !backend.service_exists(&name) => Err((
            RootErrorCode::InvalidInput,
            format!("No service named '{name}' is enabled in {SERVICE_DIR}."),
        )),
        ResolvedAct::Core(core) => {
            let bytes = backend.core_bytes(&core.name).ok_or_else(|| {
                (
                    RootErrorCode::InvalidInput,
                    format!("No core named '{}' is in {CORES_DIR}.", core.name),
                )
            })?;
            let copy = backend.person_home().join(CORES_IN_HOME).join(&core.name);
            Ok(ResolvedAct::Core(CoreAct {
                bytes,
                copy: copy.to_string_lossy().into_owned(),
                ..core
            }))
        }
        act => Ok(act),
    }
}

/// The audit outcome of an act refused before its ask.
pub(super) fn refused_before_ask(act: &RootAct, code: RootErrorCode, unsupported: &str) -> String {
    match act {
        RootAct::Action { thing, act, args }
            if code == RootErrorCode::PermissionDenied
                && matches!(RootAction::named(thing, act), Some(RootAction::Service(_)))
                && args
                    .get(ARG_NAME)
                    .and_then(Value::as_str)
                    .is_some_and(|name| service_act_refusal(act, name).is_some()) =>
        {
            "refused:kept_up".to_string()
        }
        _ if code == RootErrorCode::PermissionDenied => unsupported.to_string(),
        _ => format!("error:{}", code.as_str()),
    }
}

fn parse_package_list(value: Option<&Value>, action_name: &str) -> Result<Vec<String>, (RootErrorCode, String)> {
    let Some(arr) = value.and_then(Value::as_array) else {
        return Err((
            RootErrorCode::InvalidInput,
            format!("Action '{action_name}' requires a non-empty '{ARG_PACKAGES}' array."),
        ));
    };
    if arr.is_empty() || arr.len() > MAX_PACKAGES_PER_ACT {
        return Err((
            RootErrorCode::InvalidInput,
            format!("Action '{action_name}' takes between 1 and {MAX_PACKAGES_PER_ACT} packages."),
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(name) = item.as_str() else {
            return Err((
                RootErrorCode::InvalidInput,
                format!("Each package for '{action_name}' must be a string."),
            ));
        };
        if !is_valid_xbps_package_name(name) {
            return Err((
                RootErrorCode::InvalidInput,
                format!("Invalid XBPS package name '{name}'."),
            ));
        }
        out.push(name.to_string());
    }
    Ok(out)
}

/// Sanitizes an untrusted identifier into a safe single-line log token.
pub(super) fn sanitize_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.chars().take(64) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':') {
            out.push(ch);
        } else {
            out.push('?');
        }
    }
    if out.is_empty() { "empty".to_string() } else { out }
}

/// One validated act or ordered list of acts placed behind a single Fulcrum ask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ResolvedPlan {
    Single(ResolvedAct),
    Batch(Vec<ResolvedAct>),
}

impl ResolvedPlan {
    pub(super) fn canonical_act_text(&self) -> String {
        match self {
            Self::Single(act) => act.canonical_lines().join("\n"),
            Self::Batch(acts) => {
                let mut out = format!("batch ({} acts):", acts.len());
                for (i, act) in acts.iter().enumerate() {
                    let lines = act.canonical_lines();
                    for (j, line) in lines.iter().enumerate() {
                        out.push('\n');
                        if j == 0 {
                            let _ = write!(out, "{}. {line}", i + 1);
                        } else {
                            let _ = write!(out, "   {line}");
                        }
                    }
                }
                out
            }
        }
    }

    pub(super) fn audit_op(&self) -> String {
        match self {
            Self::Single(act) => act.audit_label().to_string(),
            Self::Batch(acts) => format!("batch:{}", acts.len()),
        }
    }
}
