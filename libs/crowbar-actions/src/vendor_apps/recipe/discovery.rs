use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::entry::{AppKind, Entry, MAX_RECIPE_BYTES};
use super::model::{ASKS_FOR_A_VERSION, Recipe};
use super::validate::check_name;

/// Where CrowbarOS's own recipes are, owned by root.
pub const SHIPPED_RECIPES_DIR: &str = "/usr/share/crowbaros/recipes";
/// Names another folder for the shipped recipes, for the tests alone: they
/// cannot write to /usr/share.
const SHIPPED_OVERRIDE: &str = "CROWBAR_INSTALL_SHIPPED_RECIPES";
const ASK_FOR_A_PASSWORD: [&str; 13] = [
    "chsh", "doas", "gpg", "login", "passwd", "pinentry", "pkexec", "run0", "ssh", "ssh-add", "su", "sudo", "sudoedit",
];

/// A recipe as the command found it.
pub struct Found {
    /// The app's name, which its recipe file is called.
    pub name: String,
    /// The recipe file it was read from.
    pub path: PathBuf,
    /// The exact text used to parse the recipe.
    pub toml: String,
    /// The app the recipe describes, read and checked.
    pub entry: Entry,
    /// Whether it is the person's own, from their folder.
    pub mine: bool,
    /// The shipped recipe a person's takes the place of.
    pub replaces: Option<PathBuf>,
}

impl Found {
    /// Refuses what only a recipe CrowbarOS ships may ask for. A recipe of
    /// the person's own may add Void packages, runs no command as root, and has
    /// root put no file in place. It is no app of Void's packages alone, names
    /// no next step, asks the app for its version in one plain word, and adds
    /// no command that a person would give a password to.
    pub fn allowed(&self) -> Result<(), String> {
        if !self.mine {
            return Ok(());
        }
        if self.entry.void().is_some() {
            return Err("Void's packages need no recipe of your own. Without one, install an app of the catalog with `crowbar vendor-apps install`, and any other package with `crowbar software install`".into());
        }
        if self.entry.next.is_some() {
            return Err("only a recipe that comes with CrowbarOS names a next step (`[next]`)".into());
        }
        let recipe = self.entry.download();
        if recipe.is_some_and(|recipe| recipe.system.is_some()) {
            return Err("only a recipe that comes with CrowbarOS can add files as root (`[system]`)".into());
        }
        if recipe.is_some_and(|recipe| !recipe.asks_plainly_for_its_version()) {
            return Err(format!(
                "`version` of a recipe of your own is the program with one of {} after it, and no other argument",
                ASKS_FOR_A_VERSION.map(|word| format!("`{word}`")).join(", ")
            ));
        }
        let added = recipe.map_or_default(Recipe::commands_added);
        if let Some(name) = added.into_iter().find(|name| ASK_FOR_A_PASSWORD.contains(name)) {
            return Err(format!(
                "a recipe of your own adds no command called `{name}`, which people give their password to. Link the program under another name"
            ));
        }
        match recipe.and_then(|recipe| recipe.root.as_ref()) {
            Some(root) if !(root.install.is_empty() && root.remove.is_empty()) => Err(
                "a recipe of your own may add Void packages (`root.packages`), and runs no other command as root"
                    .into(),
            ),
            _ => Ok(()),
        }
    }

    /// The recipe of an app that is downloaded from its maker, or why there is
    /// none.
    pub fn download(&self) -> Result<&Recipe, String> {
        self.entry.download().ok_or_else(|| {
            let is = match self.entry.source.kind() {
                AppKind::Void => "comes from Void's repositories",
                AppKind::Download | AppKind::Web => "is a web app",
            };
            format!("{} {is}, and has no release of a maker's to download", self.name)
        })
    }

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

/// The file that gives an app's recipe, read or not.
pub struct RecipeFile {
    /// Where it is.
    pub path: PathBuf,
    /// Whether it is the person's own, from their folder.
    pub mine: bool,
    /// The shipped recipe a person's takes the place of.
    pub replaces: Option<PathBuf>,
}

impl RecipeFile {
    fn shipped(folder: &Path, name: &str) -> Self {
        Self {
            path: folder.join(format!("{name}.toml")),
            mine: false,
            replaces: None,
        }
    }

    /// The recipe in this file, for the app of this name.
    fn read(self, name: &str) -> Result<Found, String> {
        let toml = self.text()?;
        self.checked(name, toml)
    }

    fn text(&self) -> Result<String, String> {
        let unread = |e: String| format!("cannot read the recipe {}: {e}", self.path.display());
        let bytes =
            crowbar_fs::read_regular_bounded(&self.path, MAX_RECIPE_BYTES).map_err(|e| unread(e.to_string()))?;
        String::from_utf8(bytes).map_err(|e| unread(e.to_string()))
    }

    fn checked(self, name: &str, toml: String) -> Result<Found, String> {
        let Self { path, mine, replaces } = self;
        let refused = |e: String| format!("the recipe {file} is refused: {e}", file = path.display());
        let entry = Entry::parse(name, &toml).map_err(refused)?;
        let found = Found {
            name: name.to_string(),
            path: path.clone(),
            toml,
            entry,
            mine,
            replaces,
        };
        found.allowed().map_err(refused)?;
        Ok(found)
    }
}

/// The recipes in the folder `shipped`, by name, but those of the names
/// `is_left_out` answers for. It reads no other folder, and passes over a
/// recipe that is refused.
pub(in crate::vendor_apps) fn shipped_recipes(shipped: &Path, is_left_out: impl Fn(&str) -> bool) -> Vec<Found> {
    let mut names = BTreeSet::new();
    let _ = add_names(shipped, &mut names);
    let read = |name: String| RecipeFile::shipped(shipped, &name).read(&name).ok();
    names
        .into_iter()
        .filter(|name| !is_left_out(name))
        .filter_map(read)
        .collect()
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
    /// Where CrowbarOS's lists of the files root may put in place are, beside
    /// the recipes it ships.
    pub fn system_files(&self) -> PathBuf {
        self.shipped.with_file_name("system-files")
    }

    /// The person's folder, `person`, and the folder CrowbarOS ships its
    /// recipes in.
    pub fn new(person: PathBuf) -> Places {
        let shipped =
            std::env::var_os(SHIPPED_OVERRIDE).map_or_else(|| PathBuf::from(SHIPPED_RECIPES_DIR), PathBuf::from);
        Places { person, shipped }
    }

    /// The file `find` reads for this name, or None when neither folder has
    /// one, or the name is not an app's. It says nothing of whether the recipe in it can be used.
    pub fn file(&self, name: &str) -> Option<RecipeFile> {
        check_name(name).ok()?;
        let file = format!("{name}.toml");
        let person = self.person.join(&file);
        let shipped = self.shipped.join(&file);
        // Use symlink_metadata so a broken user symlink errors instead of falling back to shipped.
        let mine = std::fs::symlink_metadata(&person).is_ok();
        let ships = shipped.is_file();
        let (path, replaces) = match (mine, ships) {
            (true, ships) => (person, ships.then_some(shipped)),
            (false, true) => (shipped, None),
            (false, false) => return None,
        };
        Some(RecipeFile { path, mine, replaces })
    }

    /// The recipe of this name, or None when neither folder has one. A
    /// person's recipe that cannot be read, or that asks for more than one
    /// of their own may, is an error, never passed over.
    pub fn find(&self, name: &str) -> Result<Option<Found>, String> {
        check_name(name)?;
        self.file(name).map(|file| file.read(name)).transpose()
    }

    /// The Void app of this name that CrowbarOS ships, whatever the person has
    /// under that name. A recipe that cannot be used is an error where its text
    /// may be a Void app's.
    pub fn void_app(&self, name: &str) -> Result<Option<Found>, String> {
        check_name(name)?;
        let file = RecipeFile::shipped(&self.shipped, name);
        let is_missing = |e: std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
        if std::fs::symlink_metadata(&file.path).is_err_and(is_missing) {
            return Ok(None);
        }
        let toml = file.text()?;
        if !toml.contains("void") {
            return Ok(None);
        }
        Ok(Some(file.checked(name, toml)?).filter(|found| found.entry.void().is_some()))
    }

    /// The name of every recipe CrowbarOS ships.
    pub fn shipped_names(&self) -> Result<BTreeSet<String>, String> {
        let mut names = BTreeSet::new();
        add_names(&self.shipped, &mut names)?;
        Ok(names)
    }

    /// Lists every valid recipe known across the person's folder and
    /// CrowbarOS's shipped folder (person's recipes win over shipped ones of
    /// the same name). Unreadable or malformed `.toml` files are reported in
    /// the returned warnings rather than hiding valid recipes.
    pub fn list_all(&self) -> (Vec<Found>, Vec<String>) {
        let mut names = BTreeSet::new();
        let mut warnings = Vec::new();
        for dir in [&self.person, &self.shipped] {
            if let Err(why) = add_names(dir, &mut names) {
                warnings.push(why);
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

fn add_names(dir: &Path, names: &mut BTreeSet<String>) -> Result<(), String> {
    let unread = |e: std::io::Error| format!("cannot list recipes in {}: {e}", dir.display());
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        entries => entries.map_err(unread)?,
    };
    let mut every_one = Ok(());
    for entry in entries {
        match entry {
            Ok(entry) => {
                let file = entry.file_name();
                let name = file.to_str().and_then(|file| file.strip_suffix(".toml"));
                names.extend(name.filter(|name| check_name(name).is_ok()).map(str::to_string));
            }
            Err(e) => every_one = Err(unread(e)),
        }
    }
    every_one
}
