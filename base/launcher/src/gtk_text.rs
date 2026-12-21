//! GTK's text scaling in GSettings, for the apps that read it there and not
//! from the portal, as GTK 3 apps do. The appearance watch notes each saved
//! text size and returns at once. One worker gives the latest to `gsettings`,
//! as the person on their session bus, through `CommandRunner`.

use super::CommandRunner;
use super::app::person_tool;
use crate::sys::Account;
use crowbar_actions::gsettings;
use crowbar_theme::typography::TextSize;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct Sizes {
    wanted: Option<TextSize>,
    given: Option<TextSize>,
    pending: bool,
}

/// The saved text size and the one GSettings last took from this launcher.
#[derive(Default)]
pub(super) struct TextScaling {
    sizes: Mutex<Sizes>,
    changed: Condvar,
}

impl TextScaling {
    fn sizes(&self) -> MutexGuard<'_, Sizes> {
        self.sizes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes the saved text size and returns at once. A size GSettings
    /// refused is offered again each time the saved appearance changes.
    pub(super) fn want(&self, size: TextSize) {
        let mut sizes = self.sizes();
        sizes.wanted = Some(size);
        sizes.pending = sizes.given != Some(size);
        if sizes.pending {
            self.changed.notify_one();
        }
    }

    /// Gives GSettings the factor for the latest wanted size, unless it has
    /// it or none is waiting. Whether `gsettings` was run.
    pub(super) fn give(&self, person: &Account, runner: &mut dyn CommandRunner) -> bool {
        let size = {
            let mut sizes = self.sizes();
            let waiting = std::mem::take(&mut sizes.pending);
            match sizes.wanted {
                Some(size) if waiting && sizes.given != Some(size) => size,
                _ => return false,
            }
        };
        let mut command = person_tool(gsettings::PROGRAM_PATH, person);
        command
            .env("DBUS_SESSION_BUS_ADDRESS", crate::session_bus::address(person.uid))
            .args(gsettings::text_scaling_args(size));
        match runner.output(&mut command) {
            Ok(out) if out.success => {
                let mut sizes = self.sizes();
                sizes.given = Some(size);
                sizes.pending = sizes.wanted != sizes.given;
            }
            Ok(out) => eprintln!(
                "Could not give GTK the text size: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            Err(error) => eprintln!("Could not give GTK the text size: {error}"),
        }
        true
    }

    /// Gives each wanted size as it arrives, for as long as the launcher runs.
    pub(super) fn run(&self, person: &Account, runner: &mut dyn CommandRunner) -> ! {
        loop {
            let mut sizes = self.sizes();
            while !sizes.pending {
                sizes = self.changed.wait(sizes).unwrap_or_else(PoisonError::into_inner);
            }
            drop(sizes);
            self.give(person, runner);
        }
    }
}
