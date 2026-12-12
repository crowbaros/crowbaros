use std::collections::BTreeSet;
use std::path::PathBuf;

use super::model::Recipe;
use super::validate::{check_name, parse};

/// Where CrowbarOS's own recipes are, owned by root.
pub const SHIPPED_RECIPES_DIR: &str = "/usr/share/crowbaros/recipes";
/// Names another folder for the shipped recipes, for the tests alone: they
/// cannot write to /usr/share.
const SHIPPED_OVERRIDE: &str = "CROWBAR_INSTALL_SHIPPED_RECIPES";

/// A recipe as the command found it.
pub struct Found {
    /// The app's name, which its recipe file is called.
    pub name: String,
    /// The recipe file it was read from.
    pub path: PathBuf,
    /// The exact text used to parse the recipe.
    pub toml: String,
    /// The recipe, read and checked.
    pub recipe: Recipe,
    /// Whether it is the person's own, from their folder.
    pub mine: bool,
    /// The shipped recipe a person's takes the place of.
    pub replaces: Option<PathBuf>,
}

impl Found {
    /// What the command says about where the recipe came from.
    pub fn describe(&self) -> String {
        match &self.replaces {
            Some(shipped) => format!(
                "Using your recipe {}, which takes the place of CrowbarOS's {}.",
                self.path.display(),
                shipped.display()
            ),
            None if self.mine => format!("Using your recipe {}.", self.path.display()),
            None => format!("Using CrowbarOS's recipe {}.", self.path.display()),
        }
    }
}

/// Where the command looks for recipes: the person's folder first, then
/// CrowbarOS's.
pub struct Places {
    /// The person's own recipes.
    pub person: PathBuf,
    /// The recipes CrowbarOS ships.
    pub shipped: PathBuf,
}

impl Places {
    /// The person's folder, `person`, and the folder CrowbarOS ships its
    /// recipes in.
    pub fn new(person: PathBuf) -> Places {
        let shipped =
            std::env::var_os(SHIPPED_OVERRIDE).map_or_else(|| PathBuf::from(SHIPPED_RECIPES_DIR), PathBuf::from);
        Places { person, shipped }
    }

    /// The recipe of this name, or None when neither folder has one. A
    /// person's recipe that cannot be read is an error, never passed over.
    pub fn find(&self, name: &str) -> Result<Option<Found>, String> {
        check_name(name)?;
        let file = format!("{name}.toml");
        let person = self.person.join(&file);
        let shipped = self.shipped.join(&file);
        // Use symlink_metadata so a broken user symlink errors instead of falling back to shipped.
        let theirs = std::fs::symlink_metadata(&person).is_ok();
        let (path, mine, replaces) = match (theirs, shipped.is_file()) {
            (true, true) => (person, true, Some(shipped)),
            (true, false) => (person, true, None),
            (false, true) => (shipped, false, None),
            (false, false) => return Ok(None),
        };
        let toml =
            std::fs::read_to_string(&path).map_err(|e| format!("cannot read the recipe {}: {e}", path.display()))?;
        let recipe = parse(&toml).map_err(|e| format!("the recipe {} is refused: {e}", path.display()))?;
        Ok(Some(Found {
            name: name.to_string(),
            path,
            toml,
            recipe,
            mine,
            replaces,
        }))
    }

    /// Lists every valid recipe known across the person's folder and
    /// CrowbarOS's shipped folder (person's recipes win over shipped ones of
    /// the same name). Unreadable or malformed `.toml` files are reported in
    /// the returned warnings rather than hiding valid recipes.
    pub fn list_all(&self) -> (Vec<Found>, Vec<String>) {
        let mut names = BTreeSet::new();
        let mut warnings = Vec::new();
        for dir in [&self.person, &self.shipped] {
            let entries = match std::fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    warnings.push(format!("cannot list recipes in {}: {e}", dir.display()));
                    continue;
                }
            };
            for entry in entries {
                let Ok(entry) = entry else { continue };
                let file_name = entry.file_name();
                let Some(file_str) = file_name.to_str() else {
                    continue;
                };
                let Some(stem) = file_str.strip_suffix(".toml") else {
                    continue;
                };
                if check_name(stem).is_ok() {
                    names.insert(stem.to_string());
                }
            }
        }
        let mut found = Vec::new();
        for name in names {
            match self.find(&name) {
                Ok(Some(recipe)) => found.push(recipe),
                Ok(None) => {}
                Err(err) => warnings.push(err),
            }
        }
        (found, warnings)
    }
}
