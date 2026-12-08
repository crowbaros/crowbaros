use super::Backend;
use crate::snapshots::Change;
use crowbar_ipc::root_helper::{
    MAX_COMMAND_ARG_BYTES, MAX_COMMAND_ARGS, MAX_PACKAGES_PER_ACT, RootAct, RootErrorCode, SERVICE_DIR, SnapshotChange,
    is_valid_service_name, is_valid_snapshot_label, is_valid_xbps_package_name, service_act_refusal,
};
use serde_json::Value;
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
        verb: ServiceVerb,
        name: String,
    },
    /// An explicit root command: the absolute program it runs, its arguments,
    /// and its working directory. Never a shell string.
    Command {
        program: String,
        args: Vec<String>,
        cwd: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SoftwareAct {
    Install { packages: Vec<String>, sync: bool },
    Remove { packages: Vec<String> },
    Update,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PowerAct {
    Restart,
    Off,
    Sleep,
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
                Self::Create { .. } => "create".into(),
                Self::Restore { .. } => "restore".into(),
            },
            label: self.label().to_string(),
        }
    }
}

/// What a service act does: `sv`'s own word for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ServiceVerb {
    Start,
    Stop,
    Restart,
}

impl ServiceVerb {
    /// The act's word, in its action name (`services start`) and to `sv`.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }

    fn from_act(act: &str) -> Option<Self> {
        match act {
            "start" => Some(Self::Start),
            "stop" => Some(Self::Stop),
            "restart" => Some(Self::Restart),
            _ => None,
        }
    }
}

impl ResolvedAct {
    /// Exact executable path and argv spawned as root on yes, or `None` for a
    /// snapshot change, which the root helper makes itself.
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
            Self::Power(PowerAct::Restart) => ("/usr/bin/reboot", Vec::new()),
            Self::Power(PowerAct::Off) => ("/usr/bin/poweroff", Vec::new()),
            Self::Power(PowerAct::Sleep) => ("/usr/bin/zzz", Vec::new()),
            // sv waits up to 7s for the service to reach its target state and exits nonzero otherwise.
            Self::Service { verb, name } => (
                "/usr/bin/sv",
                vec![verb.as_str().into(), format!("{SERVICE_DIR}/{name}")],
            ),
            Self::Snapshots(_) => return None,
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
                ServiceVerb::Start => "act:services.start",
                ServiceVerb::Stop => "act:services.stop",
                ServiceVerb::Restart => "act:services.restart",
            },
            Self::Command { .. } => "act:command",
        }
    }

    /// Canonical, human-readable lines describing this exact act and its command.
    fn canonical_lines(&self) -> Vec<String> {
        let command = self
            .command_spec()
            .map(|(program, args)| {
                std::iter::once(program)
                    .chain(args)
                    .map(|word| quote_word(&word))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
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
                format!("action: services {}", verb.as_str()),
                format!("service: {name}"),
                match verb {
                    ServiceVerb::Start => "effect: runit starts the service".into(),
                    ServiceVerb::Stop => {
                        "effect: the service stops until it is started again or the machine restarts".into()
                    }
                    ServiceVerb::Restart => "effect: the service stops and starts again".into(),
                },
                format!("command: {command}"),
            ],
        }
    }

    /// Validates a [`RootAct`] into a [`ResolvedAct`], or returns an error before
    /// any ask is raised.
    pub(super) fn resolve(act: &RootAct, needs_index: &dyn Fn() -> bool) -> Result<Self, (RootErrorCode, String)> {
        match act {
            RootAct::Action { thing, act, args } if thing == "software" && act == "install" => {
                let obj = args.as_object().ok_or_else(|| {
                    (
                        RootErrorCode::InvalidInput,
                        "Action 'software install' requires a JSON object of arguments.".into(),
                    )
                })?;
                for key in obj.keys() {
                    if !matches!(key.as_str(), "packages" | "sync") {
                        return Err((
                            RootErrorCode::InvalidInput,
                            format!("Action 'software install' does not accept argument '{key}'."),
                        ));
                    }
                }
                let packages = parse_package_list(obj.get("packages"), "software install")?;
                let sync = match obj.get("sync") {
                    None => needs_index(),
                    Some(Value::Bool(b)) => *b,
                    Some(_) => {
                        return Err((
                            RootErrorCode::InvalidInput,
                            "Argument 'sync' for 'software install' must be a boolean.".into(),
                        ));
                    }
                };
                Ok(Self::Software(SoftwareAct::Install { packages, sync }))
            }
            RootAct::Action { thing, act, args } if thing == "software" && act == "remove" => {
                let obj = args.as_object().ok_or_else(|| {
                    (
                        RootErrorCode::InvalidInput,
                        "Action 'software remove' requires a JSON object of arguments.".into(),
                    )
                })?;
                for key in obj.keys() {
                    if key != "packages" {
                        return Err((
                            RootErrorCode::InvalidInput,
                            format!("Action 'software remove' does not accept argument '{key}'."),
                        ));
                    }
                }
                let packages = parse_package_list(obj.get("packages"), "software remove")?;
                Ok(Self::Software(SoftwareAct::Remove { packages }))
            }
            RootAct::Action { thing, act, args } if thing == "software" && act == "update" => {
                if !no_arguments(args) {
                    return Err((
                        RootErrorCode::InvalidInput,
                        "Action 'software update' takes no arguments.".into(),
                    ));
                }
                Ok(Self::Software(SoftwareAct::Update))
            }
            RootAct::Action { thing, act, args }
                if thing == "power" && matches!(act.as_str(), "restart" | "off" | "sleep") =>
            {
                if !no_arguments(args) {
                    return Err((
                        RootErrorCode::InvalidInput,
                        format!("Action 'power {act}' takes no arguments."),
                    ));
                }
                Ok(Self::Power(match act.as_str() {
                    "restart" => PowerAct::Restart,
                    "off" => PowerAct::Off,
                    _ => PowerAct::Sleep,
                }))
            }
            RootAct::Action { thing, act, args }
                if thing == "snapshots" && matches!(act.as_str(), "create" | "restore") =>
            {
                let label = parse_snapshot_label(args, act)?;
                Ok(Self::Snapshots(if act == "create" {
                    SnapshotAct::Create { label }
                } else {
                    SnapshotAct::Restore { label }
                }))
            }
            RootAct::Action { thing, act, args } if thing == "services" && ServiceVerb::from_act(act).is_some() => {
                let verb = ServiceVerb::from_act(act).unwrap_or(ServiceVerb::Start);
                let name = parse_service_name(args, act)?;
                if let Some(reason) = service_act_refusal(act, &name) {
                    return Err((RootErrorCode::PermissionDenied, reason));
                }
                Ok(Self::Service { verb, name })
            }
            RootAct::Action { thing, act, .. } => Err((
                RootErrorCode::PermissionDenied,
                format!(
                    "The root helper does not carry out system-changing or unsupported action '{thing} {act}' yet; only read-only root queries and the software, power, snapshot, and service actions are allowed."
                ),
            )),
            RootAct::Command { argv, cwd } => resolve_command(argv, cwd),
        }
    }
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
            c if c.is_control() => out.push_str(&format!("\\u{{{:04X}}}", c as u32)),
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
    if let Some(key) = obj.keys().find(|key| *key != "label") {
        return Err(invalid(format!(
            "Action 'snapshots {act}' does not accept argument '{key}'."
        )));
    }
    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Action 'snapshots {act}' requires a 'label' string.")))?;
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
    if let Some(key) = obj.keys().find(|key| *key != "name") {
        return Err(invalid(format!(
            "Action 'services {act}' does not accept argument '{key}'."
        )));
    }
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Action 'services {act}' requires a 'name' string.")))?;
    if !is_valid_service_name(name) {
        return Err(invalid(format!(
            "Invalid service name '{}': use 1 to 64 letters, digits, dots, hyphens, underscores, or '@', starting with any of them but a dot or a hyphen.",
            name.escape_default()
        )));
    }
    Ok(name.to_string())
}

/// Refuses, before any ask, a service act on a service Base does not have.
pub(super) fn check_service_is_there(act: &ResolvedAct, backend: &dyn Backend) -> Result<(), (RootErrorCode, String)> {
    match act {
        ResolvedAct::Service { name, .. } if !backend.service_exists(name) => Err((
            RootErrorCode::InvalidInput,
            format!("No service named '{name}' is enabled in {SERVICE_DIR}."),
        )),
        _ => Ok(()),
    }
}

/// The audit outcome of an act refused before its ask.
pub(super) fn refused_before_ask(act: &RootAct, code: RootErrorCode, unsupported: &str) -> String {
    match act {
        RootAct::Action { thing, act, args }
            if code == RootErrorCode::PermissionDenied
                && thing == "services"
                && args
                    .get("name")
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
            format!("Action '{action_name}' requires a non-empty 'packages' array."),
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
                            out.push_str(&format!("{}. {line}", i + 1));
                        } else {
                            out.push_str(&format!("   {line}"));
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
