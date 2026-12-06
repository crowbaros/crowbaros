// SPDX-License-Identifier: MIT
//! Vendor app OS actions (`vendor-apps list`, `vendor-apps show`,
//! `vendor-apps save`, `vendor-apps install`, `vendor-apps remove`,
//! `vendor-apps update`) and the underlying recipe engine (ADR 0040, ADR 0042,
//! ADR 0049, ADR 0054).

pub(crate) mod beneath;
pub(crate) mod checksum;
pub(crate) mod desktop_entry;
pub(crate) mod exec;
pub(crate) mod fetch;
pub(crate) mod format;
pub mod install;
pub(crate) mod journal;
pub(crate) mod launcher;
pub(crate) mod machine;
pub(crate) mod origin;
pub mod recipe;
pub(crate) mod step;
pub mod store;
#[cfg(test)]
pub(crate) mod testdir;
pub(crate) mod version;
pub(crate) mod void;

use crate::error::ActionError;
use crate::root_helper;
use crowbar_ipc::root_helper::OutputStream;
use recipe::{Recipe, RootCommand};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::Path;

/// Empty arguments object for `vendor-apps list`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsListArgs {}

/// Arguments for `vendor-apps show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsShowArgs {
    pub name: String,
}

/// Arguments for `vendor-apps save`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSaveArgs {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<Recipe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toml: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_release: Option<bool>,
}

/// Arguments for `vendor-apps install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsInstallArgs {
    pub name: String,
}

/// Arguments for `vendor-apps remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsRemoveArgs {
    pub name: String,
}

/// Arguments for `vendor-apps update`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsUpdateArgs {
    #[serde(default)]
    pub names: Vec<String>,
}

/// One vendor app entry returned by `vendor-apps list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSummary {
    pub name: String,
    pub description: String,
    pub format: Option<String>,
    pub updates_itself: Option<bool>,
    pub needs_root: bool,
    pub source: String,
    pub replaces_shipped: bool,
    pub recipe_path: Option<String>,
    pub origin: Option<String>,
    pub installed: bool,
    pub version: Option<String>,
    pub version_error: Option<String>,
}

/// Result returned by `vendor-apps list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppList {
    pub apps: Vec<VendorAppSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Detailed view of one vendor app returned by `vendor-apps show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppDetails {
    pub name: String,
    pub description: String,
    pub format: Option<String>,
    pub updates_itself: Option<bool>,
    pub needs_root: bool,
    pub source: String,
    pub replaces_shipped: bool,
    pub recipe_path: Option<String>,
    pub toml: Option<String>,
    pub origin: Option<String>,
    pub installed: bool,
    pub version: Option<String>,
    pub version_error: Option<String>,
    pub installed_path: Option<String>,
    pub links: BTreeMap<String, String>,
    pub creates: Vec<String>,
    pub root_packages: Vec<String>,
    pub root_install: Vec<RootCommand>,
    pub root_remove: Vec<RootCommand>,
}

/// Live release probe returned by `vendor-apps save` when `check_release` is true.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedRelease {
    pub origin: String,
    pub release: String,
    pub asset: String,
    pub sha256: String,
    pub checksum_source: String,
}

/// Result returned by `vendor-apps save`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSaveResult {
    pub name: String,
    pub path: String,
    pub replaces_shipped: bool,
    pub needs_root: bool,
    pub toml: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_release: Option<CheckedRelease>,
}

/// Result returned by `vendor-apps install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppInstallResult {
    pub name: String,
    pub origin: String,
    pub release: String,
    pub asset: String,
    pub sha256: String,
    pub installed_path: String,
    pub version: Option<String>,
    pub links: Vec<String>,
    pub desktop_entries: Vec<String>,
    pub root_acts_ran: usize,
}

/// Result returned by `vendor-apps remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppRemoveResult {
    pub name: String,
    pub removed_path: String,
    pub removed_links: Vec<String>,
    pub removed_creates: Vec<String>,
    pub removed_desktop_files: usize,
    pub root_acts_ran: usize,
}

/// Per-app outcome in `vendor-apps update`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppUpdateItem {
    pub name: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub root_acts_ran: usize,
}

/// Result returned by `vendor-apps update`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppUpdateResult {
    pub results: Vec<VendorAppUpdateItem>,
}

type SinkPtr = *mut (dyn FnMut(OutputStream, &str) + 'static);

thread_local! {
    static OUTPUT_SINK: Cell<Option<SinkPtr>> = const { Cell::new(None) };
}

struct SinkGuard(Option<SinkPtr>);

impl Drop for SinkGuard {
    fn drop(&mut self) {
        OUTPUT_SINK.with(|cell| cell.set(self.0));
    }
}

/// Runs `f` with a thread-local output sink so all progress lines (including
/// recovery notices, vendor install step output, and root helper output) flow
/// to `on_output` without polluting process stdout.
fn with_output_sink<T, F>(mut on_output: impl FnMut(OutputStream, &str), f: F) -> T
where
    F: FnOnce() -> T,
{
    let trait_obj: &mut dyn FnMut(OutputStream, &str) = &mut on_output;
    // SAFETY: `SinkGuard` restores the previous sink before `with_output_sink`
    // returns (including on unwind), so the erased pointer never outlives
    // `on_output` and is only accessed on this thread.
    let ptr: SinkPtr = unsafe { std::mem::transmute::<*mut dyn FnMut(OutputStream, &str), SinkPtr>(trait_obj) };
    let prev = OUTPUT_SINK.with(|cell| cell.replace(Some(ptr)));
    let _guard = SinkGuard(prev);
    f()
}

pub(crate) fn has_output_sink() -> bool {
    OUTPUT_SINK.with(|cell| cell.get().is_some())
}

pub(crate) fn emit_chunk(stream: OutputStream, text: &str) {
    if let Some(ptr) = OUTPUT_SINK.with(Cell::get) {
        // SAFETY: pointer is installed by `with_output_sink` on this thread and
        // stays valid until `SinkGuard` drops.
        unsafe { (*ptr)(stream, text) };
    } else {
        match stream {
            OutputStream::Stdout => print!("{text}"),
            OutputStream::Stderr => eprint!("{text}"),
        }
    }
}

pub(crate) fn emit_out_line(line: &str) {
    if has_output_sink() {
        emit_chunk(OutputStream::Stdout, &format!("{line}\n"));
    } else {
        println!("{line}");
    }
}

pub(crate) fn emit_err_line(line: &str) {
    if has_output_sink() {
        emit_chunk(OutputStream::Stderr, &format!("{line}\n"));
    } else {
        eprintln!("{line}");
    }
}

/// Lists all known vendor-app recipes and which are installed, with versions.
pub fn list() -> Result<VendorAppList, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    list_in(&cx)
}

/// Same as [`list`] with an explicit [`install::Context`].
pub fn list_in(cx: &install::Context) -> Result<VendorAppList, ActionError> {
    with_output_sink(|_, _| {}, || install::list_apps(cx))
}

/// Shows one vendor app's recipe details, TOML, installed state, and root acts.
pub fn show(name: &str) -> Result<VendorAppDetails, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    show_in(&cx, name)
}

/// Same as [`show`] with an explicit [`install::Context`].
pub fn show_in(cx: &install::Context, name: &str) -> Result<VendorAppDetails, ActionError> {
    with_output_sink(|_, _| {}, || install::show_app(cx, name))
}

/// Validates and saves a person's recipe in `~/.config/crowbaros/recipes/<name>.toml`.
pub fn save(args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    save_in(&cx, args)
}

/// Same as [`save`] with an explicit [`install::Context`].
pub fn save_in(cx: &install::Context, args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError> {
    with_output_sink(|_, _| {}, || install::save_recipe(cx, args))
}

/// Installs a vendor app by recipe name using the default root helper socket,
/// streaming live output to `on_output`.
pub fn install(name: &str, on_output: impl FnMut(OutputStream, &str)) -> Result<VendorAppInstallResult, ActionError> {
    install_at(&root_helper::default_socket_path(), name, on_output)
}

/// Same as [`install`] targeting an explicit root helper socket path.
pub fn install_at(
    root_helper_socket: &Path,
    name: &str,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppInstallResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    install_in(&cx, root_helper_socket, name, on_output)
}

/// Same as [`install_at`] with an explicit [`install::Context`].
pub fn install_in(
    cx: &install::Context,
    root_helper_socket: &Path,
    name: &str,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppInstallResult, ActionError> {
    with_output_sink(on_output, || install::install_app(cx, root_helper_socket, name))
}

/// Removes an installed vendor app using the default root helper socket,
/// streaming live output to `on_output`.
pub fn remove(name: &str, on_output: impl FnMut(OutputStream, &str)) -> Result<VendorAppRemoveResult, ActionError> {
    remove_at(&root_helper::default_socket_path(), name, on_output)
}

/// Same as [`remove`] targeting an explicit root helper socket path.
pub fn remove_at(
    root_helper_socket: &Path,
    name: &str,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppRemoveResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    remove_in(&cx, root_helper_socket, name, on_output)
}

/// Same as [`remove_at`] with an explicit [`install::Context`].
pub fn remove_in(
    cx: &install::Context,
    root_helper_socket: &Path,
    name: &str,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppRemoveResult, ActionError> {
    with_output_sink(on_output, || install::remove_app(cx, root_helper_socket, name))
}

/// Updates installed vendor apps (or the named subset) using the default root
/// helper socket, streaming live output to `on_output`.
pub fn update(
    names: &[String],
    on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppUpdateResult, ActionError> {
    update_at(&root_helper::default_socket_path(), names, on_output)
}

/// Same as [`update`] targeting an explicit root helper socket path.
pub fn update_at(
    root_helper_socket: &Path,
    names: &[String],
    on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppUpdateResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    update_in(&cx, root_helper_socket, names, on_output)
}

/// Same as [`update_at`] with an explicit [`install::Context`].
pub fn update_in(
    cx: &install::Context,
    root_helper_socket: &Path,
    names: &[String],
    on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppUpdateResult, ActionError> {
    with_output_sink(on_output, || install::update_apps(cx, root_helper_socket, names))
}

/// Whether this process is the system's root: user ID 0, which is 0 outside
/// any user namespace too. Root inside a namespace of its own, as Base's
/// build root runs its tests, is an ordinary account outside it and can
/// change nothing root owns. A mapping that cannot be read counts as root.
pub fn is_systems_root() -> bool {
    // SAFETY: geteuid(2) takes nothing and cannot fail.
    let uid = unsafe { libc::geteuid() };
    uid == 0
        && std::fs::read_to_string("/proc/self/uid_map")
            .map(|map| outside_id(&map, uid) == Some(0))
            .unwrap_or(true)
}

/// The user ID outside this namespace that `uid` inside it is, from the
/// lines of `/proc/self/uid_map`: `<inside> <outside> <count>`. None when
/// no line maps it.
pub(crate) fn outside_id(map: &str, uid: u32) -> Option<u32> {
    map.lines().find_map(|line| {
        let mut words = line.split_whitespace().map(|w| w.parse::<u64>().ok());
        let (inside, outside, count) = (words.next()??, words.next()??, words.next()??);
        let uid = u64::from(uid);
        (inside <= uid && uid < inside + count).then(|| (outside + uid - inside) as u32)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_the_system_s_only_where_it_maps_to_root_outside() {
        // The system's own namespace, and a container that shares its IDs.
        assert_eq!(outside_id("         0          0 4294967295\n", 0), Some(0));
        // `unshare -r`, as Base's build root runs its tests, and a namespace
        // with subordinate IDs besides.
        assert_eq!(outside_id("         0       1000          1\n", 0), Some(1000));
        assert_eq!(outside_id("0 1000 1\n1 100000 65536\n", 0), Some(1000));
        assert_eq!(outside_id("0 1000 1\n1 100000 65536\n", 5), Some(100004));
        assert_eq!(outside_id("1 100000 65536\n", 0), None);
        assert_eq!(outside_id("garbage\n", 0), None);
    }
}
