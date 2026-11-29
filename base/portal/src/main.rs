//! `crowbar-portal`: Base's backend for the portal's Settings (ADR 0041). The
//! session bus starts it when the portal first asks, as the person and in the
//! apps' environment. It reports the person's saved appearance as the portal's
//! colour scheme, dark or light, and tells apps when it changes.

mod appearance;
mod service;
mod settings;

use crowbar_theme::ThemeStore;

fn main() {
    if let Err(error) = run() {
        eprintln!("crowbar-portal: {error}");
        std::process::exit(1);
    }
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
