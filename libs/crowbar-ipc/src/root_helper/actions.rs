// SPDX-License-Identifier: MIT
//! The root helper's typed OS actions, as both ends of its socket read and
//! write them: each action's name, the arguments it takes, and what the root
//! helper answers for it.
//!
//! A caller makes its request with one of [`RootAct`]'s constructors, and the
//! root helper finds the action with [`RootAction::named`] and reads its
//! arguments by the same keys. The root helper serializes its answer into
//! the `result` of [`super::RootReply::Ok`], and the caller reads the same
//! type back. Each answer declares its fields in the order they go on the
//! wire.

use super::{RootAct, RootRequest, SystemCopyEdit, SystemFilesRequest, UpdateRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// The package names of `software install` and `software remove`: an array
/// of strings.
pub const ARG_PACKAGES: &str = "packages";

/// Whether `software install` syncs XBPS's repository index first: a
/// boolean. Left out, the root helper syncs when an index is missing.
pub const ARG_SYNC: &str = "sync";

/// The snapshot's label for `snapshots create` and `snapshots restore`: a
/// string.
pub const ARG_LABEL: &str = "label";

/// The service's name for each act on a service, the core's for
/// `diagnostics core`, and the app's for `system-files remove` and
/// `system-files installed`: a string.
pub const ARG_NAME: &str = "name";

/// The zone's name for `time-zone set`: a string.
pub const ARG_ZONE: &str = "zone";

/// The files of `system-copy apply`: an array of [`SystemCopyEdit`].
pub const ARG_CHANGES: &str = "changes";
pub const ARG_DELEGATED_COPY: &str = "delegated_copy";

/// The record `system-copy undo` takes back: a string.
pub const ARG_RECORD: &str = "record";

/// One of the machine's power acts, each carried out as root behind the ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAct {
    Restart,
    Off,
    Sleep,
}

impl PowerAct {
    /// The act's word in its action name: `power restart`, `power off`, `power sleep`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Restart => "restart",
            Self::Off => "off",
            Self::Sleep => "sleep",
        }
    }

    /// The program the root helper runs for the act, with no arguments.
    pub const fn program(self) -> &'static str {
        match self {
            Self::Restart => "/usr/bin/reboot",
            Self::Off => "/usr/bin/poweroff",
            Self::Sleep => "/usr/bin/zzz",
        }
    }
}

/// One of the acts on a service, each carried out as root behind the ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServiceAct {
    Start,
    Stop,
    Restart,
    /// Turned on: started now, and each time the machine starts.
    Enable,
    /// Turned off: stopped now, and no longer started with the machine.
    Disable,
}

impl ServiceAct {
    /// Every act on a service.
    pub const ALL: [Self; 5] = [Self::Start, Self::Stop, Self::Restart, Self::Enable, Self::Disable];

    /// The act's word in its action name: `services start`, and so on.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Enable => "enable",
            Self::Disable => "disable",
        }
    }

    /// The act whose word is `name`, or `None` when it is none of them.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|act| act.name() == name)
    }
}

/// A typed OS action the root helper knows, by its two-word name
/// (`<thing> <act>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootAction {
    SoftwareInstall,
    SoftwareRemove,
    SoftwareUpdate,
    SoftwareUpdateEverything,
    Power(PowerAct),
    SnapshotsList,
    SnapshotsCreate,
    SnapshotsRestore,
    Service(ServiceAct),
    DiagnosticsCore,
    TimeZoneSet,
    SystemCopyApply,
    SystemCopyUndo,
    SystemCopyApplied,
    SystemFilesInstall,
    SystemFilesRemove,
    SystemFilesInstalled,
}

impl RootAction {
    /// Every action the root helper knows.
    pub const ALL: [Self; 23] = [
        Self::SoftwareInstall,
        Self::SoftwareRemove,
        Self::SoftwareUpdate,
        Self::SoftwareUpdateEverything,
        Self::Power(PowerAct::Restart),
        Self::Power(PowerAct::Off),
        Self::Power(PowerAct::Sleep),
        Self::SnapshotsList,
        Self::SnapshotsCreate,
        Self::SnapshotsRestore,
        Self::Service(ServiceAct::Start),
        Self::Service(ServiceAct::Stop),
        Self::Service(ServiceAct::Restart),
        Self::Service(ServiceAct::Enable),
        Self::Service(ServiceAct::Disable),
        Self::DiagnosticsCore,
        Self::TimeZoneSet,
        Self::SystemCopyApply,
        Self::SystemCopyUndo,
        Self::SystemCopyApplied,
        Self::SystemFilesInstall,
        Self::SystemFilesRemove,
        Self::SystemFilesInstalled,
    ];

    /// The first word of the action's name: what it acts on.
    pub const fn thing(self) -> &'static str {
        match self {
            Self::SoftwareInstall | Self::SoftwareRemove | Self::SoftwareUpdate | Self::SoftwareUpdateEverything => {
                "software"
            }
            Self::Power(_) => "power",
            Self::SnapshotsList | Self::SnapshotsCreate | Self::SnapshotsRestore => "snapshots",
            Self::Service(_) => "services",
            Self::DiagnosticsCore => "diagnostics",
            Self::TimeZoneSet => "time-zone",
            Self::SystemCopyApply | Self::SystemCopyUndo | Self::SystemCopyApplied => "system-copy",
            Self::SystemFilesInstall | Self::SystemFilesRemove | Self::SystemFilesInstalled => "system-files",
        }
    }

    /// The second word of the action's name: what it does.
    pub const fn act(self) -> &'static str {
        match self {
            Self::SoftwareInstall => "install",
            Self::SoftwareRemove => "remove",
            Self::SoftwareUpdate => "update",
            Self::SoftwareUpdateEverything => "update-everything",
            Self::Power(act) => act.name(),
            Self::SnapshotsList => "list",
            Self::SnapshotsCreate => "create",
            Self::SnapshotsRestore => "restore",
            Self::Service(act) => act.name(),
            Self::DiagnosticsCore => "core",
            Self::TimeZoneSet => "set",
            Self::SystemCopyApply => "apply",
            Self::SystemCopyUndo => "undo",
            Self::SystemCopyApplied => "applied",
            Self::SystemFilesInstall => "install",
            Self::SystemFilesRemove => "remove",
            Self::SystemFilesInstalled => "installed",
        }
    }

    /// The action named `<thing> <act>`, or `None` when the root helper
    /// knows none by that name.
    pub fn named(thing: &str, act: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|action| action.thing() == thing && action.act() == act)
    }

    fn with(self, args: Map<String, Value>) -> RootAct {
        RootAct::Action {
            thing: self.thing().to_string(),
            act: self.act().to_string(),
            args: Value::Object(args),
        }
    }
}

fn one_argument(key: &str, value: Value) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert(key.to_string(), value);
    args
}

impl RootAct {
    /// `software install` of `packages`, which changes no package that is
    /// installed. With `sync` left out, the root helper syncs XBPS's
    /// repository index when one is missing.
    pub fn software_install(packages: &[String], sync: Option<bool>) -> Self {
        let mut args = one_argument(ARG_PACKAGES, Value::from(packages));
        if let Some(sync) = sync {
            args.insert(ARG_SYNC.to_string(), Value::Bool(sync));
        }
        RootAction::SoftwareInstall.with(args)
    }

    /// `software remove` of `packages`.
    pub fn software_remove(packages: &[String]) -> Self {
        RootAction::SoftwareRemove.with(one_argument(ARG_PACKAGES, Value::from(packages)))
    }

    /// `software update`, which takes no arguments.
    pub fn software_update() -> Self {
        RootAction::SoftwareUpdate.with(Map::new())
    }

    /// `software update-everything` of what `request` names, asked for by
    /// itself and never in a batch.
    pub fn software_update_everything(request: &UpdateRequest) -> Self {
        Self::Action {
            thing: RootAction::SoftwareUpdateEverything.thing().to_string(),
            act: RootAction::SoftwareUpdateEverything.act().to_string(),
            args: serde_json::json!(request),
        }
    }

    /// `power restart`, `power off`, or `power sleep`, which take no arguments.
    pub fn power(act: PowerAct) -> Self {
        RootAction::Power(act).with(Map::new())
    }

    /// `snapshots list`, which takes no arguments.
    pub fn snapshots_list() -> Self {
        RootAction::SnapshotsList.with(Map::new())
    }

    /// `snapshots create` of a snapshot named `label`.
    pub fn snapshots_create(label: &str) -> Self {
        RootAction::SnapshotsCreate.with(one_argument(ARG_LABEL, Value::from(label)))
    }

    /// `snapshots restore` of the snapshot named `label`.
    pub fn snapshots_restore(label: &str) -> Self {
        RootAction::SnapshotsRestore.with(one_argument(ARG_LABEL, Value::from(label)))
    }

    /// `services start`, or another act, on the service named `name`.
    pub fn service(act: ServiceAct, name: &str) -> Self {
        RootAction::Service(act).with(one_argument(ARG_NAME, Value::from(name)))
    }

    /// `diagnostics core` of the core named `name` in
    /// [`super::CORES_DIR`].
    pub fn diagnostics_core(name: &str) -> Self {
        RootAction::DiagnosticsCore.with(one_argument(ARG_NAME, Value::from(name)))
    }

    /// `time-zone set` to the zone named `zone`.
    pub fn time_zone_set(zone: &str) -> Self {
        RootAction::TimeZoneSet.with(one_argument(ARG_ZONE, Value::from(zone)))
    }

    /// `system-copy apply` of `changes`, each with both sides of its file.
    pub fn system_copy_apply(changes: &[SystemCopyEdit]) -> Self {
        RootAction::SystemCopyApply.with(one_argument(ARG_CHANGES, serde_json::json!(changes)))
    }

    pub fn delegated_system_copy_apply(copy: &str, changes: &[SystemCopyEdit]) -> Self {
        let mut args = one_argument(ARG_CHANGES, serde_json::json!(changes));
        args.insert(ARG_DELEGATED_COPY.into(), copy.into());
        RootAction::SystemCopyApply.with(args)
    }

    /// `system-copy undo` of what `record` says was applied.
    pub fn system_copy_undo(record: &str) -> Self {
        RootAction::SystemCopyUndo.with(one_argument(ARG_RECORD, Value::from(record)))
    }

    /// `system-copy applied`, which takes no arguments.
    pub fn system_copy_applied() -> Self {
        RootAction::SystemCopyApplied.with(Map::new())
    }

    /// `system-files install` of the files `request` lists.
    pub fn system_files_install(request: &SystemFilesRequest) -> Self {
        Self::Action {
            thing: RootAction::SystemFilesInstall.thing().to_string(),
            act: RootAction::SystemFilesInstall.act().to_string(),
            args: serde_json::json!(request),
        }
    }

    /// `system-files remove` of the files put in place for the app `name`.
    pub fn system_files_remove(name: &str) -> Self {
        RootAction::SystemFilesRemove.with(one_argument(ARG_NAME, Value::from(name)))
    }

    /// `system-files installed` for the app `name`. It reads no other app's
    /// record.
    pub fn system_files_installed(name: &str) -> Self {
        RootAction::SystemFilesInstalled.with(one_argument(ARG_NAME, Value::from(name)))
    }
}

/// What a caller adds when the root helper went away before it answered an act
/// that changes files. Only the records can say what became of them.
pub const APPLIED_ANSWER_LOST: &str =
    "Some files may have changed. See what took effect with: crowbar system-copy applied";

/// How [`refusal_of_an_install`] starts when a newer system would take the
/// install.
pub const UPDATE_THE_SYSTEM_FIRST: &str = "The system has to be updated first";

const TOGETHER: &str = "Void's packages are updated together, never one alone.";
const IF_NO_UPDATE_WAITS: &str = "If no update waits, ";

/// Why an install stops, in words, by its dry run, `xbps-install -n`: the rows
/// that printed, or the error XBPS ended it with. `None` when it only adds
/// packages or sets up one that is there and that another needs, and for an
/// error that XBPS alone can tell. An unknown row counts as a change of a
/// package that is installed. A package asked for by name that is there and
/// not set up has no row: XBPS calls it installed.
pub fn refusal_of_an_install(
    dry_run: Result<&str, &str>,
    installed_version: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    match dry_run {
        Ok(rows) => change_of_what_is_there(rows),
        Err(error) => stopped_by_xbps(error, installed_version).map(|why| format!("{why}\n{error}")),
    }
}

fn stopped_by_xbps(error: &str, installed_version: impl Fn(&str) -> Option<String>) -> Option<String> {
    let is_behind = [
        "due to unresolved shlibs",
        "due to unresolved dependencies",
        "package must be updated, please run",
    ];
    if is_behind.iter().any(|sign| error.contains(sign)) {
        return Some(format!(
            "{UPDATE_THE_SYSTEM_FIRST}: this does not go with the packages that are installed. {TOGETHER} {IF_NO_UPDATE_WAITS}try again later."
        ));
    }
    let conflicts: Vec<Conflict<'_>> = error.lines().filter_map(Conflict::of).collect();
    let (mut in_the_way, mut too_old) = (BTreeSet::new(), BTreeSet::new());
    let mut proposed = None;
    for conflict in &conflicts {
        if conflict.is_with_an_older_one {
            too_old.insert(name_of(conflict.with));
        } else if conflict.is_with_an_installed_one {
            in_the_way.insert(name_of(conflict.with));
        } else {
            for (id, other) in [(conflict.with, conflict.package), (conflict.package, conflict.with)] {
                let name = name_of(id);
                if let Some(version) = installed_version(name) {
                    if id == format!("{name}-{version}") {
                        in_the_way.insert(name);
                    } else {
                        proposed.get_or_insert((name, name_of(other)));
                    }
                    break;
                }
            }
        }
    }
    too_old.retain(|name| !in_the_way.contains(name));
    let names = Vec::from_iter(in_the_way).join(", ");
    if !too_old.is_empty() {
        let old = Vec::from_iter(too_old).join(", ");
        let too = if names.is_empty() {
            String::new()
        } else {
            format!(" It also conflicts with {names}. Remove {names} in any case.")
        };
        return Some(format!(
            "{UPDATE_THE_SYSTEM_FIRST}: this conflicts with the installed version of {old}. {TOGETHER} {IF_NO_UPDATE_WAITS}remove {old} first, then try again.{too}"
        ));
    }
    if names.is_empty() {
        if let Some((package, with)) = proposed {
            return Some(format!(
                "{package} is already installed. The version this would bring conflicts with {with}. Try again later."
            ));
        }
        let conflict = conflicts.first()?;
        let (package, with) = (name_of(conflict.package), name_of(conflict.with));
        return Some(format!(
            "{package} and {with} can't be installed together, so it was stopped."
        ));
    }
    Some(format!(
        "It conflicts with {names}, so it was stopped. Remove {names} first, then try again."
    ))
}

struct Conflict<'a> {
    package: &'a str,
    with: &'a str,
    is_with_an_installed_one: bool,
    is_with_an_older_one: bool,
}

impl<'a> Conflict<'a> {
    fn of(line: &'a str) -> Option<Self> {
        let (first, second) = line.split_once("CONFLICT: ")?.1.split_once(" with ")?;
        let installed = second.strip_prefix("installed pkg ");
        let (second, matched_by) = installed.unwrap_or(second).split_once(' ')?;
        let (package, with) = if installed.is_some() {
            (first, second)
        } else {
            (second, first)
        };
        Some(Self {
            package,
            with,
            is_with_an_installed_one: installed.is_some(),
            is_with_an_older_one: installed.is_some() && matched_by.contains('<'),
        })
    }
}

fn name_of(package: &str) -> &str {
    package.rsplit_once('-').map_or(package, |(name, _)| name)
}

fn change_of_what_is_there(rows: &str) -> Option<String> {
    let (mut other_versions, mut gone) = (Vec::new(), Vec::new());
    for row in rows
        .lines()
        .filter(|row| !row.trim().is_empty() && !row.starts_with("[*] "))
    {
        let mut columns = row.split_whitespace();
        let package = columns.next().unwrap_or_default();
        match columns.next() {
            Some("install" | "configure" | "hold") => {}
            Some("remove") => gone.push(name_of(package)),
            _ => other_versions.push(package),
        }
    }
    if !other_versions.is_empty() {
        return Some(format!(
            "{UPDATE_THE_SYSTEM_FIRST}: this needs other versions of packages that are installed ({}). {TOGETHER}",
            other_versions.join(", ")
        ));
    }
    (!gone.is_empty()).then(|| {
        let gone = gone.join(", ");
        format!("It would take the place of {gone}, so it was stopped. Remove {gone} first, then try again.")
    })
}

const BATCH_FAILED_AT: &str = "Batch failed at act ";

/// The error of a batch of `total` acts whose act `at`, counted from 1, failed
/// with `message`. None after it ran.
pub fn batch_failure(at: usize, total: usize, message: &str) -> String {
    format!("{BATCH_FAILED_AT}{at} of {total}: {message}")
}

/// Whether an act stopped with `error` because a newer system comes first, by
/// [`refusal_of_an_install`], alone or as the first of a batch.
pub fn waits_for_an_update(error: &str) -> bool {
    without_its_batch(error).starts_with(UPDATE_THE_SYSTEM_FIRST)
}

/// What to do where no update waits after all, by an error that
/// [`waits_for_an_update`]: the end of its sentence, such as `try again later.`
pub fn if_no_update_waits(error: &str) -> Option<&str> {
    let words = without_its_batch(error).lines().next()?;
    words
        .starts_with(UPDATE_THE_SYSTEM_FIRST)
        .then(|| words.split_once(IF_NO_UPDATE_WAITS))?
        .map(|(_, what)| what)
}

/// What the first act of a batch said, where `error` is the [`batch_failure`] of
/// that one, or else all of `error`: after a later one it matters that others
/// ran.
pub fn without_its_batch(error: &str) -> &str {
    let said = || {
        let (total, said) = error
            .strip_prefix(BATCH_FAILED_AT)?
            .strip_prefix("1 of ")?
            .split_once(": ")?;
        total.parse::<usize>().ok().map(|_| said)
    };
    said().unwrap_or(error)
}

impl RootRequest {
    /// Whether the request is one act that changes files and records it.
    pub fn changes_files(&self) -> bool {
        let Self::Act {
            act: RootAct::Action { thing, act, .. },
            ..
        } = self
        else {
            return false;
        };
        matches!(
            RootAction::named(thing, act),
            Some(RootAction::SystemCopyApply | RootAction::SystemCopyUndo)
        )
    }
}

/// One read-only Btrfs system snapshot reported by Base's root helper.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub label: String,
    pub created: String,
    pub exclusive_bytes: Option<u64>,
}

/// System snapshot inventory and any rollback staged for the next boot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotInventory {
    pub snapshots: Vec<Snapshot>,
    pub pending: Option<String>,
}

/// Answer after a snapshot was made, or staged to restore at the next boot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotChange {
    pub action: String,
    pub label: String,
}

/// Answer once the service is in its new state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceActResult {
    pub action: String,
    pub service: String,
    pub exit_code: i32,
}

/// Answer after `diagnostics core` copied a core to the person: the core's
/// name, the program that dumped it, where the copy is, and how many bytes
/// it holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreCopy {
    pub core: String,
    pub program: String,
    pub path: String,
    pub bytes: u64,
}

/// Answer after `time-zone set`: the machine's time zone now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeZoneChange {
    pub zone: String,
}

/// Answer after a power act's command ran as root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerActResult {
    pub action: String,
    pub exit_code: i32,
}

/// Result returned after a Void package transaction succeeds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoftwareResult {
    pub action: String,
    #[serde(default)]
    pub packages: Vec<String>,
    pub exit_code: i32,
}

/// What the root helper writes after `software update`, which names no
/// package: a [`SoftwareResult`] with no `packages` at all. A caller reads it
/// as a [`SoftwareResult`], whose `packages` are then empty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoftwareUpdateResult {
    pub action: String,
    pub exit_code: i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::root_helper::{AppPackages, CleanUpRequest, RootRequest, SystemCopyFile, SystemFile};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn what_the_first_act_said_is_the_same_in_a_batch_and_alone_and_a_later_one_keeps_its_place(at in prop_oneof![Just(1usize), 2usize..99], total in 1usize..99, said in "[^B]\\PC{0,40}(\n\\PC{0,40})?") {
            let error = batch_failure(at, total, &said);
            prop_assert_eq!(without_its_batch(&error), if at == 1 { &said } else { &error });
            prop_assert_eq!(without_its_batch(&said), &said);
        }
    }

    proptest! {
        #[test]
        fn an_install_goes_on_exactly_when_it_changes_no_package_that_is_there(
            rows in prop::collection::btree_map(
                "[a-z]{1,8}(-[a-z]{1,4})?",
                prop::sample::select(vec!["install", "configure", "hold", "remove", "update", "reinstall", "downgrade", "other"]),
                0..6,
            ),
        ) {
            let row = |(name, action): (&String, &&str)| format!("{name}-1.0_1 {action} x86_64 https://repo.example.org 40 10\n");
            let printed: String = rows.iter().map(row).collect();
            let printed = format!("[*] Updating repository `https://repo.example.org' ...\n\n{printed}");
            let refusal = refusal_of_an_install(Ok(&printed), |_| None);
            let leaves_it = |action: &str| ["install", "configure", "hold"].contains(&action);
            prop_assert_eq!(refusal.is_none(), rows.values().all(|action| leaves_it(action)));
            let refusal = refusal.unwrap_or_default();
            let has_to_update = rows.values().any(|action| !leaves_it(action) && *action != "remove");
            prop_assert_eq!(refusal.starts_with(UPDATE_THE_SYSTEM_FIRST), has_to_update);
            for (name, action) in rows.iter().filter(|(_, action)| !leaves_it(action)) {
                let is_told = !has_to_update || *action != "remove";
                prop_assert!(!is_told || refusal.contains(name.as_str()), "{} {}", name, refusal);
            }
        }
    }

    proptest! {
        #[test]
        fn a_conflict_waits_for_an_update_exactly_when_a_newer_version_takes_an_installed_package_out_of_the_way(
            conflicts in prop::collection::vec(("old[a-c]", any::<bool>(), prop::sample::select(vec!["", ">=0", ">0", "<2.0_1", "<=1.0_1", ">=0<2.0_1"])), 1..6),
        ) {
            let line = |(name, is_declared_by_the_new, bound): &(String, bool, &str)| if *is_declared_by_the_new {
                format!("CONFLICT: new-1.0_1 with installed pkg {name}-1.0_1 (matched by {name}{bound})\n")
            } else {
                format!("CONFLICT: {name}-1.0_1 with new-1.0_1 in transaction (matched by new{bound})\n")
            };
            let printed: String = conflicts.iter().map(line).collect();
            let refusal = refusal_of_an_install(Err(&printed), |name| (name != "new").then(|| "1.0_1".into())).unwrap();
            let words = refusal.lines().next().unwrap();
            let stays_in_the_way = |name: &str| conflicts.iter().any(|(with, by_the_new, bound)| with == name && !(*by_the_new && bound.contains('<')));
            let waits = conflicts.iter().any(|(name, ..)| !stays_in_the_way(name));
            prop_assert_eq!(waits_for_an_update(&refusal), waits);
            prop_assert_eq!(if_no_update_waits(&refusal).is_some(), waits);
            for (name, ..) in &conflicts {
                let told = words.contains(&format!("installed version of {name}")) || words.contains(&format!(", {name}")) || words.contains(&format!("conflicts with {name}"));
                prop_assert!(told, "{} {}", name, words);
            }
        }
    }

    #[test]
    fn an_install_that_xbps_stops_is_told_in_words_with_what_xbps_said_after_them() {
        let update_first = "The system has to be updated first: this does not go with the packages that are installed. Void's packages are updated together, never one alone. If no update waits, try again later.";
        let remove = "It conflicts with old-lib, so it was stopped. Remove old-lib first, then try again.";
        for (printed, words) in [
            (
                "app-1.0_1: broken, unresolvable shlib `libfoo.so.1'\nERROR: Transaction aborted due to unresolved shlibs.",
                update_first,
            ),
            (
                "MISSING: lib>=2\nERROR: Transaction aborted due to unresolved dependencies.",
                update_first,
            ),
            (
                "The 'xbps' package must be updated, please run `xbps-install -u xbps`",
                update_first,
            ),
            (
                "CONFLICT: new-1.0_1 with installed pkg old-lib-1.0_1 (matched by old-lib>=0)\nERROR: Transaction aborted due to conflicting packages.",
                remove,
            ),
            (
                "CONFLICT: old-lib-1.0_1 with new-1.0_1 in transaction (matched by new>=0)\nERROR: Transaction aborted due to conflicting packages.",
                remove,
            ),
            (
                "CONFLICT: new-1.0_1 with installed pkg old-lib-1.0_1 (matched by old-lib>=0)\nCONFLICT: new-1.0_1 with installed pkg older-2_1 (matched by older>=0)",
                "It conflicts with old-lib, older, so it was stopped. Remove old-lib, older first, then try again.",
            ),
            (
                "CONFLICT: new-1.0_1 with installed pkg old-lib-1.0_1 (matched by old-lib<2.0_1)\nERROR: Transaction aborted due to conflicting packages.",
                "The system has to be updated first: this conflicts with the installed version of old-lib. Void's packages are updated together, never one alone. If no update waits, remove old-lib first, then try again.",
            ),
            (
                "CONFLICT: new-1.0_1 with installed pkg old-lib-1.0_1 (matched by old-lib<=1.0_1)\nCONFLICT: new-1.0_1 with installed pkg older-2_1 (matched by older)",
                "The system has to be updated first: this conflicts with the installed version of old-lib. Void's packages are updated together, never one alone. If no update waits, remove old-lib first, then try again. It also conflicts with older. Remove older in any case.",
            ),
            (
                "CONFLICT: old-lib-1.0_1 with new-1.0_1 in transaction (matched by new<2.0_1)",
                remove,
            ),
            (
                "CONFLICT: old-lib-2.0_1 with new-1.0_1 in transaction (matched by new>=0)",
                "old-lib is already installed. The version this would bring conflicts with new. Try again later.",
            ),
            (
                "CONFLICT: new-1.0_1 with old-lib-2.0_1 in transaction (matched by old-lib>=2.0_1)",
                "old-lib is already installed. The version this would bring conflicts with new. Try again later.",
            ),
            (
                "CONFLICT: newer-1.0_1 with new-1.0_1 in transaction (matched by new>=0)",
                "new and newer can't be installed together, so it was stopped.",
            ),
        ] {
            let error = format!("/usr/bin/xbps-install (exit status: 8): {printed}");
            let refusal = refusal_of_an_install(Err(&error), |name| match name {
                "old-lib" => Some("1.0_1".into()),
                "older" => Some("2_1".into()),
                _ => None,
            });
            assert_eq!(refusal, Some(format!("{words}\n{error}")));
        }
        for other in [
            "ERROR: Package 'none' not found in repository pool.",
            "ERROR: Transaction aborted due to insufficient disk space.",
        ] {
            assert_eq!(refusal_of_an_install(Err(other), |_| None), None);
        }
    }

    fn request(act: RootAct) -> String {
        serde_json::to_string(&RootRequest::Act { act, thread_id: None }).unwrap()
    }

    #[test]
    fn each_request_is_written_as_callers_have_always_sent_it() {
        let ripgrep = ["ripgrep".to_string()];
        for (act, written) in [
            (
                RootAct::software_install(&ripgrep, None),
                r#"{"op":"act","act":{"kind":"action","thing":"software","act":"install","args":{"packages":["ripgrep"]}}}"#,
            ),
            (
                RootAct::software_install(&ripgrep, Some(false)),
                r#"{"op":"act","act":{"kind":"action","thing":"software","act":"install","args":{"packages":["ripgrep"],"sync":false}}}"#,
            ),
            (
                RootAct::software_remove(&["tree".to_string(), "jq".to_string()]),
                r#"{"op":"act","act":{"kind":"action","thing":"software","act":"remove","args":{"packages":["tree","jq"]}}}"#,
            ),
            (
                RootAct::software_update(),
                r#"{"op":"act","act":{"kind":"action","thing":"software","act":"update","args":{}}}"#,
            ),
            (
                RootAct::power(PowerAct::Restart),
                r#"{"op":"act","act":{"kind":"action","thing":"power","act":"restart","args":{}}}"#,
            ),
            (
                RootAct::power(PowerAct::Off),
                r#"{"op":"act","act":{"kind":"action","thing":"power","act":"off","args":{}}}"#,
            ),
            (
                RootAct::power(PowerAct::Sleep),
                r#"{"op":"act","act":{"kind":"action","thing":"power","act":"sleep","args":{}}}"#,
            ),
            (
                RootAct::snapshots_list(),
                r#"{"op":"act","act":{"kind":"action","thing":"snapshots","act":"list","args":{}}}"#,
            ),
            (
                RootAct::snapshots_create("before-update"),
                r#"{"op":"act","act":{"kind":"action","thing":"snapshots","act":"create","args":{"label":"before-update"}}}"#,
            ),
            (
                RootAct::snapshots_restore("before-update"),
                r#"{"op":"act","act":{"kind":"action","thing":"snapshots","act":"restore","args":{"label":"before-update"}}}"#,
            ),
            (
                RootAct::service(ServiceAct::Start, "sshd"),
                r#"{"op":"act","act":{"kind":"action","thing":"services","act":"start","args":{"name":"sshd"}}}"#,
            ),
            (
                RootAct::service(ServiceAct::Stop, "sshd"),
                r#"{"op":"act","act":{"kind":"action","thing":"services","act":"stop","args":{"name":"sshd"}}}"#,
            ),
            (
                RootAct::service(ServiceAct::Restart, "sshd"),
                r#"{"op":"act","act":{"kind":"action","thing":"services","act":"restart","args":{"name":"sshd"}}}"#,
            ),
            (
                RootAct::diagnostics_core("core.crowbar-lever.812.1765300000"),
                r#"{"op":"act","act":{"kind":"action","thing":"diagnostics","act":"core","args":{"name":"core.crowbar-lever.812.1765300000"}}}"#,
            ),
            (
                RootAct::time_zone_set("Europe/Paris"),
                r#"{"op":"act","act":{"kind":"action","thing":"time-zone","act":"set","args":{"zone":"Europe/Paris"}}}"#,
            ),
            (
                RootAct::system_copy_undo("a-0123abcz"),
                r#"{"op":"act","act":{"kind":"action","thing":"system-copy","act":"undo","args":{"record":"a-0123abcz"}}}"#,
            ),
            (
                RootAct::system_copy_applied(),
                r#"{"op":"act","act":{"kind":"action","thing":"system-copy","act":"applied","args":{}}}"#,
            ),
            (
                RootAct::system_files_remove("1password"),
                r#"{"op":"act","act":{"kind":"action","thing":"system-files","act":"remove","args":{"name":"1password"}}}"#,
            ),
            (
                RootAct::system_files_installed("1password"),
                r#"{"op":"act","act":{"kind":"action","thing":"system-files","act":"installed","args":{"name":"1password"}}}"#,
            ),
        ] {
            assert_eq!(request(act), written);
        }
    }

    #[test]
    fn a_request_to_update_everything_names_its_parts_and_carries_no_act() {
        let act = RootAct::software_update_everything(&UpdateRequest {
            snapshot: true,
            system: true,
            apps: vec![AppPackages {
                name: "spotify".into(),
                packages: vec!["nss".into()],
            }],
            clean_up: Some(CleanUpRequest {
                keep: vec!["gtk+3".into()],
            }),
        });
        assert_eq!(
            serde_json::to_value(act).unwrap(),
            serde_json::json!({
                "kind": "action", "thing": "software", "act": "update-everything",
                "args": {
                    "snapshot": true, "system": true, "apps": [{"name": "spotify", "packages": ["nss"]}],
                    "clean_up": {"keep": ["gtk+3"]}
                }
            })
        );
    }

    #[test]
    fn a_request_for_system_files_carries_each_file_it_lists() {
        let request = SystemFilesRequest {
            name: "1password".into(),
            version: "8.12.50".into(),
            from: "/home/alex/files".into(),
            files: vec![SystemFile::of_root("op".into(), true, "0".repeat(64))],
        };
        let act = RootAct::system_files_install(&request);
        assert_eq!(
            serde_json::to_value(act).unwrap(),
            serde_json::json!({
                "kind": "action", "thing": "system-files", "act": "install",
                "args": {
                    "name": "1password", "version": "8.12.50", "from": "/home/alex/files",
                    "files": [{"path": "op", "mode": "0755", "group": "root", "sha256": "0".repeat(64)}]
                }
            })
        );
    }

    #[test]
    fn a_request_to_apply_carries_both_sides_of_each_file() {
        let file = |text: &str| SystemCopyFile {
            mode: "0644".into(),
            text: text.into(),
        };
        let act = RootAct::system_copy_apply(&[SystemCopyEdit {
            path: "/etc/motd".into(),
            before: None,
            after: Some(file("hello\n")),
        }]);
        assert_eq!(
            serde_json::to_value(act).unwrap(),
            serde_json::json!({
                "kind": "action", "thing": "system-copy", "act": "apply",
                "args": {"changes": [{"path": "/etc/motd", "after": {"mode": "0644", "text": "hello\n"}}]}
            })
        );
    }

    #[test]
    fn every_action_is_found_by_its_own_name_and_no_other() {
        let names: Vec<String> = RootAction::ALL
            .iter()
            .map(|action| format!("{} {}", action.thing(), action.act()))
            .collect();
        assert_eq!(
            names,
            [
                "software install",
                "software remove",
                "software update",
                "software update-everything",
                "power restart",
                "power off",
                "power sleep",
                "snapshots list",
                "snapshots create",
                "snapshots restore",
                "services start",
                "services stop",
                "services restart",
                "services enable",
                "services disable",
                "diagnostics core",
                "time-zone set",
                "system-copy apply",
                "system-copy undo",
                "system-copy applied",
                "system-files install",
                "system-files remove",
                "system-files installed",
            ]
        );
        for action in RootAction::ALL {
            assert_eq!(RootAction::named(action.thing(), action.act()), Some(action));
        }
        for (thing, act) in [
            ("software", "search"),
            ("power", "start"),
            ("services", "list"),
            ("snapshots", "delete"),
            ("Software", "install"),
            ("software", "install "),
            ("", ""),
        ] {
            assert_eq!(RootAction::named(thing, act), None, "{thing} {act}");
        }
        for act in ServiceAct::ALL {
            assert_eq!(ServiceAct::named(act.name()), Some(act));
        }
        assert_eq!(ServiceAct::named("reload"), None);
    }

    #[test]
    fn a_snapshot_inventory_is_written_as_the_root_helper_sends_it() {
        let inventory = SnapshotInventory {
            snapshots: vec![
                Snapshot {
                    label: "before-update".into(),
                    created: "2026-12-04 12:00:00 +0000".into(),
                    exclusive_bytes: Some(1024),
                },
                Snapshot {
                    label: "initial".into(),
                    created: "2026-12-01 09:00:00 +0000".into(),
                    exclusive_bytes: None,
                },
            ],
            pending: Some("before-update".into()),
        };
        let written = concat!(
            r#"{"snapshots":["#,
            r#"{"label":"before-update","created":"2026-12-04 12:00:00 +0000","exclusive_bytes":1024},"#,
            r#"{"label":"initial","created":"2026-12-01 09:00:00 +0000","exclusive_bytes":null}"#,
            r#"],"pending":"before-update"}"#,
        );
        assert_eq!(serde_json::to_string(&inventory).unwrap(), written);
        assert_eq!(serde_json::from_str::<SnapshotInventory>(written).unwrap(), inventory);

        let nothing_staged = SnapshotInventory {
            snapshots: vec![Snapshot {
                label: "before-upgrade".into(),
                created: "2026-12-04 10:00:00 +0000".into(),
                exclusive_bytes: Some(4096),
            }],
            pending: None,
        };
        let written = concat!(
            r#"{"snapshots":["#,
            r#"{"label":"before-upgrade","created":"2026-12-04 10:00:00 +0000","exclusive_bytes":4096}"#,
            r#"],"pending":null}"#,
        );
        assert_eq!(serde_json::to_string(&nothing_staged).unwrap(), written);
        assert_eq!(
            serde_json::from_str::<SnapshotInventory>(written).unwrap(),
            nothing_staged
        );
        assert_eq!(
            serde_json::to_string(&SnapshotInventory {
                snapshots: Vec::new(),
                pending: None
            })
            .unwrap(),
            r#"{"snapshots":[],"pending":null}"#
        );
    }

    #[test]
    fn a_snapshot_change_is_written_as_the_root_helper_sends_it() {
        for action in ["create", "restore"] {
            let change = SnapshotChange {
                action: action.into(),
                label: "before-update".into(),
            };
            let written = format!(r#"{{"action":"{action}","label":"before-update"}}"#);
            assert_eq!(serde_json::to_string(&change).unwrap(), written);
            assert_eq!(serde_json::from_str::<SnapshotChange>(&written).unwrap(), change);
        }
        assert!(
            serde_json::from_str::<SnapshotChange>(r#"{"action":"create","label":"before-update","exit_code":0}"#)
                .is_err()
        );
    }

    #[test]
    fn a_service_acts_answer_is_written_as_the_root_helper_sends_it() {
        for action in ["start", "stop", "restart"] {
            let result = ServiceActResult {
                action: action.into(),
                service: "sshd".into(),
                exit_code: 0,
            };
            let written = format!(r#"{{"action":"{action}","service":"sshd","exit_code":0}}"#);
            assert_eq!(serde_json::to_string(&result).unwrap(), written);
            assert_eq!(serde_json::from_str::<ServiceActResult>(&written).unwrap(), result);
        }
        assert!(
            serde_json::from_str::<ServiceActResult>(r#"{"action":"stop","service":"sshd","exit_code":0,"pid":9}"#)
                .is_err()
        );
    }

    #[test]
    fn a_power_acts_answer_is_written_as_the_root_helper_sends_it() {
        for action in ["restart", "off", "sleep"] {
            let result = PowerActResult {
                action: action.into(),
                exit_code: 0,
            };
            let written = format!(r#"{{"action":"{action}","exit_code":0}}"#);
            assert_eq!(serde_json::to_string(&result).unwrap(), written);
            assert_eq!(serde_json::from_str::<PowerActResult>(&written).unwrap(), result);
        }
        assert!(serde_json::from_str::<PowerActResult>(r#"{"action":"off","exit_code":0,"packages":[]}"#).is_err());
    }

    #[test]
    fn a_package_transactions_answer_is_written_as_the_root_helper_sends_it() {
        for (action, packages, written) in [
            (
                "install",
                vec!["ripgrep".to_string()],
                r#"{"action":"install","packages":["ripgrep"],"exit_code":0}"#,
            ),
            (
                "remove",
                vec!["tree".to_string(), "jq".to_string()],
                r#"{"action":"remove","packages":["tree","jq"],"exit_code":0}"#,
            ),
        ] {
            let result = SoftwareResult {
                action: action.into(),
                packages,
                exit_code: 0,
            };
            assert_eq!(serde_json::to_string(&result).unwrap(), written);
            assert_eq!(serde_json::from_str::<SoftwareResult>(written).unwrap(), result);
        }
    }

    #[test]
    fn an_updates_answer_names_no_packages_and_reads_as_a_package_transactions() {
        let written = r#"{"action":"update","exit_code":0}"#;
        let update = SoftwareUpdateResult {
            action: "update".into(),
            exit_code: 0,
        };
        assert_eq!(serde_json::to_string(&update).unwrap(), written);
        assert_eq!(serde_json::from_str::<SoftwareUpdateResult>(written).unwrap(), update);
        assert_eq!(
            serde_json::from_str::<SoftwareResult>(written).unwrap(),
            SoftwareResult {
                action: "update".into(),
                packages: Vec::new(),
                exit_code: 0,
            }
        );
    }
}
