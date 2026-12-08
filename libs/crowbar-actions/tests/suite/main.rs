#![expect(clippy::unwrap_used, reason = "integration test helpers")]
#![expect(clippy::expect_used, reason = "integration test helpers")]

mod cli;
mod parity;
mod vendor_apps_actions;
mod vendor_apps_appimage;
mod vendor_apps_deb;
mod vendor_apps_install;
mod windows;
