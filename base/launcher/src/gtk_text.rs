//! GTK's text scaling in GSettings, for the apps that read it there and not
//! from the portal: GTK 3 apps and Chromium. It is set with `gsettings`, as
//! the person on their session bus, when the launcher starts and whenever
//! the saved text size changes. The command goes through `CommandRunner`.

use super::CommandRunner;
use super::app::person_tool;
use crate::sys::Account;
use crowbar_actions::gsettings;
use crowbar_theme::typography::TextSize;
use std::sync::{Mutex, PoisonError};

/// The text size GSettings last took from this launcher.
#[derive(Default)]
pub(super) struct TextScaling(Mutex<Option<TextSize>>);

impl TextScaling {
    /// Gives GSettings the factor for `size` unless it already has it. A
    /// failure is logged and tried again at the next change.
    pub(super) fn follow(&self, person: &Account, size: TextSize, runner: &mut dyn CommandRunner) {
        let mut given = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if *given == Some(size) {
            return;
        }
        let mut command = person_tool(gsettings::PROGRAM_PATH, person);
        command
            .env("DBUS_SESSION_BUS_ADDRESS", crate::session_bus::address(person.uid))
            .args(gsettings::text_scaling_args(size));
        match runner.output(&mut command) {
            Ok(out) if out.success => *given = Some(size),
            Ok(out) => eprintln!(
                "Could not give GTK the text size: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            Err(error) => eprintln!("Could not give GTK the text size: {error}"),
        }
    }
}
