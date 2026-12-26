// SPDX-License-Identifier: MIT

use crowbar_actions::vendor_apps::recipe::WebApp;

pub(super) fn host(address: &str) -> String {
    let address = address.to_owned();
    WebApp { address }.host()
}

pub(super) fn line(address: &str) -> String {
    let address = address.to_owned();
    WebApp { address }.description()
}

pub(super) fn label(name: &str, address: &str) -> String {
    if name == address {
        return host(address);
    }
    crowbar_actions::vendor_apps::label(name, &host(address), false)
}
