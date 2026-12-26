use super::{Context, installed};
use crate::journal;
use crowbar_actions::apps::{PERSONAL_APPLICATIONS, system_entry};
use crowbar_actions::error::ActionError;
use crowbar_actions::vendor_apps::recipe::{Found, Recipe, Source};
use std::path::{Path, PathBuf};

const PROGRAMS: [&str; 2] = ["/usr/local/bin", "/usr/bin"];
const ENTRIES: [&str; 2] = ["/usr/local/share/applications", "/usr/share/applications"];

pub(super) fn refuse_a_name_in_use(cx: &Context, found: &Found) -> Result<(), ActionError> {
    refuse_another_kind(cx, found)?;
    refuse_a_name_of_the_system_s(cx, found).map_err(ActionError::conflict)
}

pub(super) fn refuse_another_kind(cx: &Context, found: &Found) -> Result<(), ActionError> {
    match installed::now(cx, &found.name)? {
        Some(record) => installed::check_kind(&found.entry, &record).map_err(ActionError::conflict),
        None => Ok(()),
    }
}

pub(super) fn is_free(cx: &Context, name: &str, its_own: &[PathBuf]) -> bool {
    let is_nothing = |path: &PathBuf| std::fs::symlink_metadata(path).is_err();
    cx.places.file(name).is_none()
        && !journal::kept(&cx.home, name)
        && its_own.iter().all(is_nothing)
        && entry_of_the_system_s(cx, &format!("{name}.desktop")).is_none()
}

fn refuse_a_name_of_the_system_s(cx: &Context, found: &Found) -> Result<(), String> {
    if !found.mine {
        return Ok(());
    }
    let recipe = found.entry.download();
    for name in recipe.map_or_default(Recipe::commands_added) {
        let mut paths = PROGRAMS.into_iter().map(|folder| format!("{folder}/{name}"));
        if let Some(program) = paths.find(|path| std::fs::symlink_metadata(cx.home.machine().at(path)).is_ok()) {
            return Err(format!(
                "The recipe adds a command called `{name}`, which would run in place of the system's {program}. Link the program under another name."
            ));
        }
    }
    let has_its_own = match &found.entry.source {
        Source::Download(recipe) => recipe.has_launcher_entry(),
        Source::Web(_) => true,
        Source::Void(_) => false,
    };
    if let Some(there) = entry_of_the_system_s(cx, &format!("{}.desktop", found.name)).filter(|_| has_its_own) {
        return Err(format!(
            "The app would take the place of the system's {} in the launcher. Save its recipe under another name.",
            there.display()
        ));
    }
    let made = recipe.and_then(|recipe| recipe.install.as_ref());
    for path in made.map_or(&[][..], |step| &step.creates) {
        let id = Path::new(path).strip_prefix(PERSONAL_APPLICATIONS).ok();
        let id = id.map(|id| id.to_string_lossy().replace('/', "-"));
        if let Some(there) = id.and_then(|id| entry_of_the_system_s(cx, &id)) {
            return Err(format!(
                "The recipe's install step makes ~/{path}, which would take the place of the system's {} in the launcher.",
                there.display()
            ));
        }
    }
    Ok(())
}

fn entry_of_the_system_s(cx: &Context, id: &str) -> Option<PathBuf> {
    ENTRIES.into_iter().find_map(|folder| {
        let folder_here = cx.home.machine().at(folder);
        let entry = system_entry(&folder_here, id)?;
        Some(Path::new(folder).join(entry.strip_prefix(&folder_here).ok()?))
    })
}
