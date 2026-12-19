// SPDX-License-Identifier: MIT
//! The vendor-app installer engine: it finds a
//! recipe's release, downloads and checks it, unpacks it into the person's
//! home, and keeps the record that lets it update or remove the app.
//!
//! `crowbar-actions` holds the seven `vendor-apps` actions' arguments, answers,
//! and recipe model. This crate carries them out, as [`Engine`] behind
//! `crowbar-actions`'s `VendorAppsPort` for the `crowbar` command, and through
//! the functions here for an app that installs in its own process.

mod beneath;
mod checksum;
mod desktop_entry;
mod digest;
mod exec;
mod fetch;
mod format;
mod install;
mod journal;
mod launcher;
mod leftovers;
mod machine;
mod origin;
mod output;
mod step;
mod store;
#[expect(
    unsafe_code,
    reason = "a pre_exec hook is unsafe by signature, and sigaction, signal, raise, and _exit have no safe call"
)]
mod sys;
mod theme;
mod version;
mod void;

use crowbar_actions::error::ActionError;
use crowbar_actions::root_helper;
use crowbar_actions::vendor_apps::{
    VendorAppCheckResult, VendorAppDetails, VendorAppInstallResult, VendorAppList, VendorAppRemoveResult,
    VendorAppSaveArgs, VendorAppSaveResult, VendorAppUpdateResult, VendorAppsPort,
};
use crowbar_ipc::root_helper::OutputStream;
use output::Output;
use sha2::{Digest, Sha256};
use std::path::Path;

/// The engine in this process, as the `vendor-apps` actions reach it.
pub struct Engine;

impl VendorAppsPort for Engine {
    fn list(&self) -> Result<VendorAppList, ActionError> {
        list()
    }

    fn show(&self, name: &str) -> Result<VendorAppDetails, ActionError> {
        show(name)
    }

    fn save(&self, args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError> {
        save(args)
    }

    fn install(
        &self,
        root_helper_socket: &Path,
        name: &str,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<VendorAppInstallResult, ActionError> {
        install_at(root_helper_socket, name, on_output)
    }

    fn remove(
        &self,
        root_helper_socket: &Path,
        name: &str,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<VendorAppRemoveResult, ActionError> {
        remove_at(root_helper_socket, name, on_output)
    }

    fn update(
        &self,
        root_helper_socket: &Path,
        names: &[String],
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<VendorAppUpdateResult, ActionError> {
        update_at(root_helper_socket, names, on_output)
    }

    fn check(&self, names: &[String]) -> Result<VendorAppCheckResult, ActionError> {
        check(names)
    }
}

/// Lists all known vendor-app recipes and which are installed, with versions.
pub fn list() -> Result<VendorAppList, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    let mut out = Output::Discard;
    install::list_apps(&cx, &mut out)
}

/// Shows one vendor app's recipe details, TOML, installed state, and root acts.
pub fn show(name: &str) -> Result<VendorAppDetails, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    let mut out = Output::Discard;
    install::show_app(&cx, name, &mut out)
}

/// Validates and saves a person's recipe in `~/.config/crowbaros/recipes/<name>.toml`.
pub fn save(args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    install::save_recipe(&cx, args)
}

/// Installs a vendor app by recipe name using the default root helper socket,
/// streaming live output to `on_output`.
pub fn install(name: &str, on_output: impl FnMut(OutputStream, &str)) -> Result<VendorAppInstallResult, ActionError> {
    install_at(&root_helper::default_socket_path(), name, on_output)
}

/// Identifies the recipe from which an install confirmation was prepared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecipeRevision([u8; 32]);

impl RecipeRevision {
    /// Uses the exact TOML returned by [`show`].
    pub fn of(toml: &str) -> Self {
        Self(Sha256::digest(toml).into())
    }
}

/// Installs only if the recipe still matches the one the person confirmed.
pub fn install_confirmed(
    name: &str,
    revision: RecipeRevision,
    mut on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppInstallResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    let mut out = Output::Captured(&mut on_output);
    install::install_app(&cx, &root_helper::default_socket_path(), name, Some(revision), &mut out)
}

/// Same as [`install`] targeting an explicit root helper socket path.
pub fn install_at(
    root_helper_socket: &Path,
    name: &str,
    mut on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppInstallResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    let mut out = Output::Captured(&mut on_output);
    install::install_app(&cx, root_helper_socket, name, None, &mut out)
}

/// Removes an installed vendor app through the root helper at
/// `root_helper_socket`, streaming live output to `on_output`.
pub fn remove_at(
    root_helper_socket: &Path,
    name: &str,
    mut on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppRemoveResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    let mut out = Output::Captured(&mut on_output);
    install::remove_app(&cx, root_helper_socket, name, &mut out)
}

/// Updates installed vendor apps (or the named subset) through the root
/// helper at `root_helper_socket`, streaming live output to `on_output`.
pub fn update_at(
    root_helper_socket: &Path,
    names: &[String],
    mut on_output: impl FnMut(OutputStream, &str),
) -> Result<VendorAppUpdateResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    let mut out = Output::Captured(&mut on_output);
    install::update_apps(&cx, root_helper_socket, names, &mut out)
}

/// Looks up the latest release of installed vendor apps (or the named
/// subset) as [`update_at`] does, and installs nothing.
pub fn check(names: &[String]) -> Result<VendorAppCheckResult, ActionError> {
    let cx = install::Context::from_env().map_err(ActionError::unavailable)?;
    let mut out = Output::Discard;
    install::check_apps(&cx, names, &mut out)
}

/// Whether this process is the system's root: user ID 0, which is 0 outside
/// any user namespace too. Root inside a namespace of its own, as Base's
/// build root runs its tests, is an ordinary account outside it and can
/// change nothing root owns. A mapping that cannot be read counts as root.
pub(crate) fn is_systems_root() -> bool {
    let uid = crowbar_ipc::peer::current_euid();
    uid == 0 && std::fs::read_to_string("/proc/self/uid_map").map_or(true, |map| outside_id(&map, uid) == Some(0))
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
        assert_eq!(outside_id("         0          0 4294967295\n", 0), Some(0));
        // Maps `unshare -r` (as in Base's build root) and subordinate-ID namespaces.
        assert_eq!(outside_id("         0       1000          1\n", 0), Some(1000));
        assert_eq!(outside_id("0 1000 1\n1 100000 65536\n", 0), Some(1000));
        assert_eq!(outside_id("0 1000 1\n1 100000 65536\n", 5), Some(100004));
        assert_eq!(outside_id("1 100000 65536\n", 0), None);
        assert_eq!(outside_id("garbage\n", 0), None);
    }
}
