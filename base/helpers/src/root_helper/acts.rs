use super::installed::Installed;
use super::quote::quote_word;
use super::system_files::SystemFilesAct;
use super::{Backend, Failure};
use crate::snapshots::Change;
use crowbar_ipc::root_helper::{
    ARG_LABEL, ARG_NAME, ARG_PACKAGES, ARG_SYNC, ARG_ZONE, ActRow, ActWords, AskAct, BatchWords, CORES_DIR,
    CORES_IN_HOME, MAX_COMMAND_ARG_BYTES, MAX_COMMAND_ARGS, MAX_PACKAGES_PER_ACT, OutputStream, RESTORE_WAITS, RootAct,
    RootAction, RootErrorCode, SERVICE_DIR, SERVICE_SOURCE_DIR, SnapshotChange, UPDATE_LABEL_REFUSED, core_program,
    is_update_snapshot_label, is_valid_service_name, is_valid_snapshot_label, is_valid_xbps_package_name,
    service_act_refusal,
};
pub(super) use crowbar_ipc::root_helper::{PowerAct, ServiceAct};
use crowbar_ipc::time_zone::{ZONEINFO_DIR, is_valid_zone_name};
use serde_json::Value;
use std::cell::{Cell, OnceCell};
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
    /// A runit service started, stopped, restarted, turned on, or turned off.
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
    /// The machine's time zone changed to this one in [`ZONEINFO_DIR`].
    TimeZone(String),
    SystemFiles(Box<SystemFilesAct>),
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

pub(super) const XBPS_INSTALL: &str = "/usr/bin/xbps-install";
pub(super) const XBPS_PKGDB: &str = "/usr/bin/xbps-pkgdb";
const XBPS_RECONFIGURE: &str = "/usr/bin/xbps-reconfigure";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SoftwareAct {
    Install {
        packages: Vec<String>,
        sync: bool,
        half_installed: Vec<String>,
        marked_together: Vec<Vec<String>>,
    },
    Remove {
        packages: Vec<String>,
    },
    Update {
        xbps_on_hold: bool,
    },
}

impl SoftwareAct {
    pub(super) fn install(packages: Vec<String>, sync: bool) -> Self {
        Self::Install {
            marked_together: vec![packages.clone()],
            half_installed: Vec::new(),
            packages,
            sync,
        }
    }

    fn install_where(packages: Vec<String>, sync: bool, installed: &Installed) -> Result<Self, String> {
        let (mut there, mut not_there) = (Vec::new(), Vec::new());
        for package in &packages {
            let behind = installed.packages_behind(package);
            if behind.is_empty() {
                not_there.push(package.clone());
            }
            for name in behind {
                if !there.contains(&name) {
                    there.push(name);
                }
            }
        }
        Ok(Self::Install {
            half_installed: installed.half_installed(&packages)?,
            packages,
            sync,
            marked_together: [there, not_there]
                .into_iter()
                .filter(|names| !names.is_empty())
                .collect(),
        })
    }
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
    /// Exact executable path and argv of each command spawned as root on yes,
    /// in order, each only once the one before it exited with success, but for
    /// what an install begins and ends with: a list of packages that does not
    /// load and a mark that fails stop nothing. An update
    /// leaves XBPS's own out while XBPS is on hold: that command would leave
    /// XBPS as it is and still update what depends on it. None for a snapshot,
    /// a time zone change or an app's system files, which the root helper
    /// changes itself, or a core's copy, which the person's account makes.
    pub(super) fn commands(&self) -> Vec<(String, Vec<String>)> {
        let (program, args) = match self {
            Self::Software(SoftwareAct::Install {
                packages,
                sync,
                half_installed,
                marked_together,
            }) => {
                let install = |args: Vec<String>| (XBPS_INSTALL.into(), args);
                let load_the_lists = sync.then(|| install(vec!["-S".into()]));
                let asked = ["-y".into(), "--".into()].into_iter().chain(packages.iter().cloned());
                let set_up = (!half_installed.is_empty()).then(|| {
                    let names = half_installed.iter().cloned();
                    (
                        XBPS_RECONFIGURE.into(),
                        std::iter::once("--".into()).chain(names).collect(),
                    )
                });
                let marks = marked_together.iter().map(|names| {
                    let chosen = ["-m", "manual", "--"].map(String::from).into_iter();
                    (XBPS_PKGDB.into(), chosen.chain(names.iter().cloned()).collect())
                });
                return load_the_lists
                    .into_iter()
                    .chain([install(asked.collect())])
                    .chain(set_up)
                    .chain(marks)
                    .collect();
            }
            Self::Command { program, args, .. } => return vec![(program.clone(), args.clone())],
            Self::Software(SoftwareAct::Remove { packages }) => {
                let mut args = Vec::with_capacity(packages.len() + 2);
                args.push("-y".into());
                args.push("--".into());
                args.extend(packages.iter().cloned());
                ("/usr/bin/xbps-remove", args)
            }
            Self::Software(SoftwareAct::Update { xbps_on_hold: false }) => {
                let install = XBPS_INSTALL.to_string();
                return vec![
                    (install.clone(), vec!["-Suy".into(), "xbps".into()]),
                    (install, vec!["-Suy".into()]),
                ];
            }
            Self::Software(SoftwareAct::Update { xbps_on_hold: true }) => (XBPS_INSTALL, vec!["-Suy".into()]),
            Self::Power(act) => (act.program(), Vec::new()),
            // sv waits up to 7s for the service to reach its target state and exits nonzero otherwise.
            Self::Service { verb, name } => {
                let does = match verb {
                    ServiceAct::Start | ServiceAct::Enable => ServiceAct::Start,
                    ServiceAct::Stop | ServiceAct::Disable => ServiceAct::Stop,
                    ServiceAct::Restart => ServiceAct::Restart,
                };
                ("/usr/bin/sv", vec![does.name().into(), format!("{SERVICE_DIR}/{name}")])
            }
            Self::Snapshots(_) | Self::Core(_) | Self::TimeZone(_) | Self::SystemFiles(_) => return Vec::new(),
        };
        vec![(program.to_string(), args)]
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

    pub(super) const fn changes_software(&self) -> bool {
        match self {
            Self::Software(_) | Self::SystemFiles(_) => true,
            Self::Service { verb, .. } => matches!(verb, ServiceAct::Enable),
            Self::Power(_) | Self::Snapshots(_) | Self::Command { .. } | Self::Core(_) | Self::TimeZone(_) => false,
        }
    }

    fn refuse_while_undone_by_a_restore(&self, backend: &dyn Backend) -> Result<(), Failure> {
        if self.changes_software() {
            refuse_while_a_restore_waits(backend)?;
        }
        Ok(())
    }

    pub(super) fn run(
        &self,
        caller_gone: &dyn Fn() -> bool,
        backend: &dyn Backend,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<Value, Failure> {
        self.refuse_while_undone_by_a_restore(backend)?;
        backend.run_resolved_act(self, caller_gone, on_output)
    }

    pub(super) fn audit_label(&self) -> &'static str {
        match self {
            Self::Software(SoftwareAct::Install { .. }) => "act:software.install",
            Self::Software(SoftwareAct::Remove { .. }) => "act:software.remove",
            Self::Software(SoftwareAct::Update { .. }) => "act:software.update",
            Self::Power(PowerAct::Restart) => "act:power.restart",
            Self::Power(PowerAct::Off) => "act:power.off",
            Self::Power(PowerAct::Sleep) => "act:power.sleep",
            Self::Snapshots(SnapshotAct::Create { .. }) => "act:snapshots.create",
            Self::Snapshots(SnapshotAct::Restore { .. }) => "act:snapshots.restore",
            Self::Service { verb, .. } => match verb {
                ServiceAct::Start => "act:services.start",
                ServiceAct::Stop => "act:services.stop",
                ServiceAct::Restart => "act:services.restart",
                ServiceAct::Enable => "act:services.enable",
                ServiceAct::Disable => "act:services.disable",
            },
            Self::Command { .. } => "act:command",
            Self::Core(_) => "act:diagnostics.core",
            Self::TimeZone(_) => "act:time-zone.set",
            Self::SystemFiles(act) => act.audit_label(),
        }
    }

    pub(super) fn sections(&self) -> Vec<ActWords> {
        let rest = match self {
            Self::SystemFiles(act) => act.each_file(),
            _ => Vec::new(),
        };
        std::iter::once(self.words()).chain(rest).collect()
    }

    pub(super) fn ask(&self) -> AskAct {
        match self {
            Self::SystemFiles(act) => {
                let mut acts = self.sections();
                acts[0].title = "What changes".into();
                AskAct::Batch(BatchWords {
                    require_person: false,
                    title: act.title(),
                    acts,
                })
            }
            _ => AskAct::One(self.words()),
        }
    }

    /// The act as its ask shows it: the title that names it, the sentence
    /// that says what it does, and its rows.
    pub(super) fn words(&self) -> ActWords {
        let commands_after = |mut rows: Vec<ActRow>| {
            let labels = std::iter::once("Command").chain(std::iter::repeat("Then"));
            rows.extend(labels.zip(self.commands()).map(|(label, (program, args))| {
                let words: Vec<_> = std::iter::once(program)
                    .chain(args)
                    .map(|word| quote_word(&word))
                    .collect();
                ActRow::machine(label, words.join(" "))
            }));
            rows
        };
        let act = |title: &str, sentence: Option<&str>, rows: Vec<ActRow>| ActWords {
            title: title.to_string(),
            sentence: sentence.map(str::to_string),
            rows,
        };
        match self {
            Self::Command { cwd, .. } => {
                let mut rows = commands_after(Vec::new());
                rows.push(ActRow::machine("In", quote_word(cwd)));
                act("Run a command as root", None, rows)
            }
            Self::Software(SoftwareAct::Install { packages, .. }) => act(
                "Install software",
                None,
                commands_after(vec![ActRow::machine("Packages", packages.join(" "))]),
            ),
            Self::Software(SoftwareAct::Remove { packages }) => act(
                "Remove software",
                None,
                commands_after(vec![ActRow::machine("Packages", packages.join(" "))]),
            ),
            Self::Software(SoftwareAct::Update { .. }) => act("Update all software", None, commands_after(Vec::new())),
            Self::Power(PowerAct::Restart) => act(
                "Restart the machine",
                Some("The machine restarts now, and apps close without saving."),
                commands_after(Vec::new()),
            ),
            Self::Power(PowerAct::Off) => act(
                "Power off the machine",
                Some("The machine powers off now, and apps close without saving."),
                commands_after(Vec::new()),
            ),
            Self::Power(PowerAct::Sleep) => act(
                "Put the machine to sleep",
                Some("The desktop locks and the machine sleeps."),
                commands_after(Vec::new()),
            ),
            Self::Snapshots(SnapshotAct::Create { label }) => act(
                "Create a snapshot",
                Some("A read-only snapshot of the system files. Your home is not in it."),
                vec![ActRow::machine("Label", label.clone())],
            ),
            Self::Snapshots(SnapshotAct::Restore { label }) => act(
                "Restore a snapshot",
                Some("The system files return to this snapshot at the next boot. Your home stays as it is."),
                vec![ActRow::machine("Label", label.clone())],
            ),
            Self::Service { verb, name } => act(
                match verb {
                    ServiceAct::Start => "Start a service",
                    ServiceAct::Stop => "Stop a service",
                    ServiceAct::Restart => "Restart a service",
                    ServiceAct::Enable => "Turn on a service",
                    ServiceAct::Disable => "Turn off a service",
                },
                Some(match verb {
                    ServiceAct::Start => "runit starts the service.",
                    ServiceAct::Stop => "The service stops until it is started again or the machine restarts.",
                    ServiceAct::Restart => "The service stops and starts again.",
                    ServiceAct::Enable => "The service starts now and each time the machine starts.",
                    ServiceAct::Disable => "The service stops now and no longer starts with the machine.",
                }),
                {
                    let mut rows = vec![ActRow::machine("Service", name.clone())];
                    match verb {
                        ServiceAct::Enable => rows.push(ActRow::machine(
                            "Links",
                            format!("{SERVICE_DIR}/{name} -> {SERVICE_SOURCE_DIR}/{name}"),
                        )),
                        ServiceAct::Disable => rows.push(ActRow::machine("Removes", format!("{SERVICE_DIR}/{name}"))),
                        ServiceAct::Start | ServiceAct::Stop | ServiceAct::Restart => {}
                    }
                    commands_after(rows)
                },
            ),
            Self::Core(core) => act(
                "Copy a core dump",
                Some(CORE_SENTENCE),
                vec![
                    ActRow::machine("Core", core.name.clone()),
                    ActRow::machine("Program", core.program.clone()),
                    ActRow::words("Size", size_words(core.bytes)),
                    ActRow::machine("Copy to", quote_word(&core.copy)),
                ],
            ),
            Self::TimeZone(zone) => act(
                "Change the time zone",
                Some("Every clock on this machine shows the time in this zone."),
                vec![ActRow::machine("Time zone", zone.clone())],
            ),
            Self::SystemFiles(act) => act.what_changes(),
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
                Ok(Self::Software(SoftwareAct::install(packages, sync)))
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
                Ok(Self::Software(SoftwareAct::Update { xbps_on_hold: false }))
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
                if is_update_snapshot_label(&label) {
                    return Err((RootErrorCode::InvalidInput, UPDATE_LABEL_REFUSED.into()));
                }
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
            Some(RootAction::TimeZoneSet) => Ok(Self::TimeZone(parse_zone_name(args)?)),
            Some(RootAction::SoftwareUpdateEverything | RootAction::SystemCopyApply | RootAction::SystemCopyUndo) => {
                Err((
                    RootErrorCode::InvalidInput,
                    format!("Ask for '{thing} {act}' by itself. It cannot be one act of a list."),
                ))
            }
            Some(
                RootAction::SnapshotsList
                | RootAction::SystemCopyApplied
                | RootAction::SystemFilesInstall
                | RootAction::SystemFilesRemove
                | RootAction::SystemFilesInstalled,
            )
            | None => Err((
                RootErrorCode::PermissionDenied,
                format!(
                    "The root helper does not carry out system-changing or unsupported action '{thing} {act}' yet; only read-only root queries and the software, power, snapshot, service, diagnostics, time zone, and system files actions are allowed."
                ),
            )),
        }
    }
}

/// What copying a core dump to the person means, as its ask says it.
const CORE_SENTENCE: &str = "Programs running as you can read the copy, the Agent among them. A core holds what its program held: one of the shell, Fulcrum, the unlock helper, or the root helper may hold your password, and one of Lever, a harness, or the keyring's daemon values from the keyring.";

/// A size as the ask gives it: in the largest of bytes, KiB, MiB, or GiB
/// that keeps it at 1 or more, with the exact count of bytes beside it.
fn size_words(bytes: u64) -> String {
    const UNITS: [(&str, u64); 3] = [("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)];
    UNITS.iter().find(|(_, size)| bytes >= *size).map_or_else(
        || format!("{bytes} bytes"),
        |(unit, size)| format!("{:.1} {unit} ({bytes} bytes)", bytes as f64 / *size as f64),
    )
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

pub(super) fn refuse_while_a_restore_waits(backend: &dyn Backend) -> Result<(), Failure> {
    if backend.restore_waits() {
        return Err((RootErrorCode::Conflict, RESTORE_WAITS.into()));
    }
    Ok(())
}

pub(super) struct Resolver<'a> {
    backend: &'a dyn Backend,
    needs_index: OnceCell<bool>,
    installed: OnceCell<Result<Installed, String>>,
    installs_software: Cell<bool>,
}

impl<'a> Resolver<'a> {
    pub(super) fn for_one_request(backend: &'a dyn Backend) -> Self {
        Self {
            backend,
            needs_index: OnceCell::new(),
            installed: OnceCell::new(),
            installs_software: Cell::new(false),
        }
    }

    pub(super) fn resolve(&self, act: &RootAct) -> Result<ResolvedAct, (RootErrorCode, String)> {
        if let RootAct::Action { thing, act, args } = act
            && let Some(action @ (RootAction::SystemFilesInstall | RootAction::SystemFilesRemove)) =
                RootAction::named(thing, act)
        {
            refuse_while_a_restore_waits(self.backend)?;
            let act = self.backend.system_files().resolve(action, args)?;
            return Ok(ResolvedAct::SystemFiles(Box::new(act)));
        }
        let needs_index = || *self.needs_index.get_or_init(|| self.backend.needs_xbps_index());
        let act = ResolvedAct::resolve(act, &needs_index)?;
        act.refuse_while_undone_by_a_restore(self.backend)?;
        if matches!(act, ResolvedAct::Software(SoftwareAct::Install { .. })) {
            self.installs_software.set(true);
        }
        against_the_system(act, self.backend, &self.installed, self.installs_software.get())
    }
}

/// What the system says of an act before its ask: an act on a service that is
/// not there for it, or a core Base does not have, is refused, but a service
/// may be turned on that an earlier act of the same request installs. A core
/// is given its size and where the person's copy goes, which the ask shows,
/// an install learns which packages are there already and which of them are
/// not set up, and an update learns whether XBPS is on hold.
fn against_the_system(
    act: ResolvedAct,
    backend: &dyn Backend,
    installed: &OnceCell<Result<Installed, String>>,
    after_an_install: bool,
) -> Result<ResolvedAct, (RootErrorCode, String)> {
    match act {
        ResolvedAct::Service { verb, name } => {
            if !(verb == ServiceAct::Enable && after_an_install) {
                backend
                    .check_service(verb, &name)
                    .map_err(|message| (RootErrorCode::InvalidInput, message))?;
            }
            Ok(ResolvedAct::Service { verb, name })
        }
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
        ResolvedAct::TimeZone(zone) if !backend.time_zone_exists(&zone) => Err((
            RootErrorCode::InvalidInput,
            format!("No time zone named '{zone}' is in {ZONEINFO_DIR}."),
        )),
        ResolvedAct::Software(SoftwareAct::Install { packages, sync, .. }) => {
            let installed = installed
                .get_or_init(|| backend.installed())
                .as_ref()
                .map_err(|why| (RootErrorCode::IoError, why.clone()))?;
            SoftwareAct::install_where(packages, sync, installed)
                .map(ResolvedAct::Software)
                .map_err(|why| (RootErrorCode::Conflict, why))
        }
        ResolvedAct::Software(SoftwareAct::Update { .. }) => Ok(ResolvedAct::Software(SoftwareAct::Update {
            xbps_on_hold: backend.xbps_on_hold(),
        })),
        act => Ok(act),
    }
}

fn parse_zone_name(args: &Value) -> Result<String, (RootErrorCode, String)> {
    let invalid = |message: String| (RootErrorCode::InvalidInput, message);
    let obj = args
        .as_object()
        .ok_or_else(|| invalid("Action 'time-zone set' requires a JSON object of arguments.".into()))?;
    if let Some(key) = obj.keys().find(|key| *key != ARG_ZONE) {
        return Err(invalid(format!(
            "Action 'time-zone set' does not accept argument '{key}'."
        )));
    }
    let zone = obj
        .get(ARG_ZONE)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Action 'time-zone set' requires a '{ARG_ZONE}' string.")))?;
    if !is_valid_zone_name(zone) {
        return Err(invalid(format!("Invalid time zone '{}'.", zone.escape_default())));
    }
    Ok(zone.to_string())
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
