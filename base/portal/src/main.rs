//! `crowbar-portal`: Base's backend for Settings and FileChooser. The
//! session bus starts it when the portal first asks, as the person and in the
//! apps' environment. It reports the person's saved appearance as the portal's
//! colour scheme, dark or light, and tells apps when it changes.

#![forbid(unsafe_code)]

mod appearance;
mod chooser;
mod service;
mod settings;

use crowbar_theme::ThemeStore;
use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(error) = run() {
        eprintln!("crowbar-portal: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run() -> Result<(), String> {
    let store = ThemeStore::for_user()?;
    let connection = zbus::blocking::Connection::session()
        .map_err(|e| format!("The backend could not reach the session bus: {e}"))?;
    service::serve(
        connection,
        service::NAME,
        appearance::Watcher::new(store),
        service::INTERVAL,
    )
}
