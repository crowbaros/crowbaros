#![expect(clippy::unwrap_used, reason = "integration test helpers")]
#![expect(clippy::expect_used, reason = "integration test helpers")]

mod cli;
mod software_jobs;
mod software_updates;
mod vendor_apps_actions;
mod vendor_apps_appimage;
mod vendor_apps_deb;
mod vendor_apps_install;
mod vendor_apps_saved;
mod vendor_apps_shipped;
mod vendor_apps_system;
mod vendor_apps_void;
mod vendor_apps_web;
mod windows;
