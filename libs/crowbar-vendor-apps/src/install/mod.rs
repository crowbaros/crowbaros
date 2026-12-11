//! What the vendor-app engine does: install, list, show, save, update, and
//! remove.

mod apply;
mod lifecycle;
mod query;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crowbar_ipc::root_helper::RootAct;

use crate::format::appimage;
use crate::output::Output;
use crate::store::{Home, Record};
use crate::{desktop_entry, is_systems_root, machine, version, void};
use crowbar_actions::error::ActionError;
use crowbar_actions::root_helper;
use crowbar_actions::software::XBPS_INSTALL_NAME;
use crowbar_actions::vendor_apps::recipe::{Format, Found, Places};

pub(crate) use apply::install_app;
pub(crate) use lifecycle::{remove_app, update_apps};
pub(crate) use query::{list_apps, save_recipe, show_app};

pub(crate) struct Context {
    pub(crate) home: Home,
    pub(crate) places: Places,
    pub(crate) arch: &'static str,
    /// Whether the system's libc is musl's.
    pub(crate) musl: bool,
}

impl Context {
    pub(crate) fn from_env() -> Result<Context, String> {
        let home = Home::from_env()?;
        let places = Places::new(home.recipes());
        Ok(Context {
            home,
            places,
            arch: std::env::consts::ARCH,
            musl: machine::is_musl(),
        })
    }

    /// The recipe of this name, saying where it came from, or why there is
    /// none, with whether Void carries the name.
    pub(super) fn recipe(&self, name: &str, out: &mut Output<'_>) -> Result<Found, ActionError> {
        if let Some(found) = self.places.find(name).map_err(ActionError::invalid_input)? {
            out.out_line(&found.describe());
            return Ok(found);
        }
        Err(missing_recipe_error(self, name))
    }
}

fn carried_by_void(name: &str) -> String {
    format!(
        "Void's repositories carry {name}: install it with `sudo {XBPS_INSTALL_NAME} {name}`. Or run `crowbar software install {name}`."
    )
}

pub(super) fn missing_recipe_error(cx: &Context, name: &str) -> ActionError {
    let void = match void::carries(name) {
        void::Carried::Yes => carried_by_void(name),
        void::Carried::No => {
            format!("Void's repositories do not carry {name} either. Create a recipe with `crowbar vendor-apps save`.")
        }
        void::Carried::Unknown(why) => format!("Whether Void's repositories carry {name} is not known: {why}."),
    };
    ActionError::invalid_input(format!(
        "there is no recipe for {name} in {} or {}.\n{void}",
        cx.home.show(&cx.places.person),
        cx.places.shipped.display()
    ))
}

pub(super) fn refuse_systems_root() -> Result<(), ActionError> {
    if is_systems_root() {
        return Err(ActionError::permission_denied(
            "crowbar vendor-apps runs as the person, never as root: nothing a vendor ships is installed as root",
        ));
    }
    Ok(())
}

pub(super) fn record_version(cx: &Context, name: &str, record: Option<&Record>) -> (Option<String>, Option<String>) {
    match record {
        Some(rec) => match reported_version(cx, name, rec) {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        },
        None => (None, None),
    }
}

/// What the app says its version is. An AppImage's is the one its launcher
/// entry gives, read from the AppImage as it is now.
pub(super) fn reported_version(cx: &Context, name: &str, record: &Record) -> Result<String, String> {
    if let Some(image) = &record.appimage {
        return appimage::version(&cx.home.app(name).join(&image.file), &image.entry);
    }
    let (program, args) = record
        .version
        .split_first()
        .ok_or("its record names no version command")?;
    let path = installed_program(cx, name, record, program)
        .ok_or_else(|| format!("its version command names {program}, which it does not link"))?;
    version::reported(&path, args)
}

/// Where the installed app keeps the program a record's command names: a
/// program it links, or one its install step made in `~/.local/bin`.
fn installed_program(cx: &Context, name: &str, record: &Record, program: &str) -> Option<PathBuf> {
    match record.links.get(program) {
        Some(target) => Some(cx.home.app(name).join(target)),
        None if crowbar_actions::vendor_apps::recipe::makes_program(&record.creates, program) => {
            Some(cx.home.bin().join(program))
        }
        None => None,
    }
}

/// How long the app's own step before removal may take.
const BEFORE_REMOVAL_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs the command the record says to run before the app is removed, as
/// the person, with no input, and says how it went. A step that fails or
/// runs out of time is said, and the removal goes on.
pub(super) fn run_before_removal(cx: &Context, name: &str, record: &Record, out: &mut Output<'_>) {
    let Some((program, args)) = record.removal.as_ref().and_then(|removal| removal.before.split_first()) else {
        return;
    };
    let shown = record
        .removal
        .as_ref()
        .map_or_default(|removal| removal.before.join(" "));
    let Some(path) = installed_program(cx, name, record, program) else {
        out.err_line(&format!(
            "crowbar vendor-apps: {name}'s step before removal names {program}, which it does not link, so it is not run"
        ));
        return;
    };
    out.out_line(&format!("Running {name}'s own step before removal: {shown}"));
    let ran = crate::exec::output_within(Command::new(&path).args(args), BEFORE_REMOVAL_TIMEOUT);
    let failed = match ran {
        Ok(Some(output)) if output.status.success() => return,
        Ok(Some(output)) => {
            let said = String::from_utf8_lossy(&output.stderr);
            let said = said.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
            if said.is_empty() {
                format!("it failed ({})", output.status)
            } else {
                format!("it failed ({}): {said}", output.status)
            }
        }
        Ok(None) => format!(
            "it did not end in {} seconds, and was stopped",
            BEFORE_REMOVAL_TIMEOUT.as_secs()
        ),
        Err(e) => format!("it cannot run: {e}"),
    };
    out.err_line(&format!(
        "crowbar vendor-apps: {name}'s step before removal, {shown}: {failed}. {name} is removed all the same."
    ));
}

pub(super) fn run_root_acts(
    root_helper_socket: &Path,
    label: &str,
    acts: &[RootAct],
    out: &mut Output<'_>,
) -> Result<usize, ActionError> {
    if acts.is_empty() {
        return Ok(0);
    }
    out.out_line(&format!(
        "Running {} {label} {} behind one Fulcrum ask...",
        acts.len(),
        if acts.len() == 1 { "act" } else { "acts" }
    ));
    root_helper::run_acts_streaming(root_helper_socket, acts, |stream, text| {
        out.chunk(stream, text);
    })?;
    Ok(acts.len())
}

/// Refuses, before anything is written, a home whose path the app's
/// launcher entry could not hold safely: its `Exec` line names the AppImage,
/// or the program a package's entry starts, by its full path.
pub(super) fn check_home(cx: &Context, found: &Found) -> Result<(), String> {
    if found.recipe.format == Format::Appimage {
        desktop_entry::exec_argument(&kept_appimage(cx, &found.name))?;
    }
    if found.recipe.format == Format::Deb && found.recipe.desktop.is_some() {
        desktop_entry::exec_argument(&kept_program(cx, found)?)?;
    }
    Ok(())
}

/// The program a package's launcher entry starts, where the app keeps it:
/// the one the recipe's `version` names, which it links.
pub(super) fn kept_program(cx: &Context, found: &Found) -> Result<PathBuf, String> {
    let program = &found.recipe.version[0];
    let links = found.recipe.links_for(cx.arch);
    let target = links
        .get(program)
        .ok_or_else(|| format!("`version` starts with `{program}`, which is not one of the programs in `links`"))?;
    Ok(cx.home.app(&found.name).join(target))
}

/// Where an app's AppImage is kept, under its fixed name.
pub(super) fn kept_appimage(cx: &Context, name: &str) -> PathBuf {
    cx.home.app(name).join(appimage::file_name(name))
}

#[cfg(test)]
mod tests {
    use super::carried_by_void;

    #[test]
    fn a_name_void_carries_is_sent_to_voids_installer_in_these_words() {
        assert_eq!(
            carried_by_void("restic"),
            "Void's repositories carry restic: install it with `sudo xbps-install restic`. Or run `crowbar software install restic`."
        );
    }
}
