// SPDX-License-Identifier: MIT

use super::preview::refuse_a_change;
use super::xbps::settle;
use super::{SoftwareResult, validate_packages};
use crate::error::ActionError;
use crate::root_helper;
use crate::vendor_apps::VendorAppsPort;
use crowbar_ipc::root_helper::{OutputStream, RootAct};
use std::path::Path;

/// Installs one or more Void packages through Base's root helper behind
/// Fulcrum's ask, streaming XBPS output chunks directly to `on_output`. What
/// `vendor_apps` has noted for its apps then loses them: they are the person's.
pub fn install(
    vendor_apps: &dyn VendorAppsPort,
    packages: &[String],
    sync: Option<bool>,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<SoftwareResult, ActionError> {
    install_at(
        &root_helper::default_socket_path(),
        vendor_apps,
        packages,
        sync,
        on_output,
    )
}

/// Same as [`install`] targeting an explicit root helper socket path.
pub fn install_at(
    socket: &Path,
    vendor_apps: &dyn VendorAppsPort,
    packages: &[String],
    sync: Option<bool>,
    mut on_output: impl FnMut(OutputStream, &str),
) -> Result<SoftwareResult, ActionError> {
    validate_packages(packages, "software install")?;
    refuse_a_change(socket, packages, sync)?;
    let value = root_helper::run_acts_streaming(socket, &[RootAct::software_install(packages, sync)], &mut on_output)?;
    settle(vendor_apps, packages, &mut on_output);
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable software install result from root helper: {e}")))
}
