//! A recipe: one TOML file that describes one vendor app (ADR 0040), and
//! where the command looks for it. The README lists every key.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Where CrowbarOS's own recipes are, owned by root.
pub const SHIPPED: &str = "/usr/share/crowbaros/recipes";
/// Names another folder for the shipped recipes, for the tests alone: they
/// cannot write to /usr/share.
pub const SHIPPED_OVERRIDE: &str = "CROWBAR_INSTALL_SHIPPED_RECIPES";

/// The architectures a recipe may name a file for, as Rust names them.
pub const ARCHITECTURES: &[&str] = &["x86_64", "aarch64"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// One line that says what the app is.
    pub description: String,
    pub format: Format,
    /// Whether the app keeps itself up to date, so `--update` leaves it.
    pub updates_itself: bool,
    /// The command that prints the app's version. Its first word is one of
    /// the programs in `links`.
    pub version: Vec<String>,
    pub origin: Origin,
    /// The file to take from a release, for each architecture.
    pub assets: BTreeMap<String, String>,
    pub checksum: Checksum,
    /// The programs linked into `~/.local/bin`: each name, and the file in
    /// the app's folder it points at. `{arch}` stands for the architecture.
    #[serde(default)]
    pub links: BTreeMap<String, String>,
    /// The vendor's own install step, run after the download is checked.
    pub install: Option<InstallStep>,
    /// What the app's launcher entry and icons are made from.
    pub desktop: Option<toml::Table>,
    /// The place for the signature a release carries. It is read, and no
    /// signature is checked yet: each install says so.
    pub signature: Option<toml::Table>,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// A tar archive compressed with gzip, unpacked into the app's folder.
    Tarball,
    /// An AppImage, kept whole and mounted with FUSE.
    Appimage,
    /// One program, plain or compressed with zstd.
    Binary,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Tarball => "tarball",
            Format::Appimage => "appimage",
            Format::Binary => "binary",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    /// A GitHub repository, `owner/name`, whose releases the app comes from.
    pub github: Option<String>,
    /// A vendor's own site, for an app not released on GitHub.
    pub url: Option<String>,
    /// Where GitHub's API answers. Only the tests name another.
    pub api: Option<String>,
    /// One release, by its tag, in place of the latest.
    pub tag: Option<String>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "source", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Checksum {
    /// GitHub's own SHA-256 of the release file.
    GithubDigest {},
    /// A file of checksums in the same release, one `<sha256>  <file>` a line.
    Sums { file: String },
    /// A named field in a JSON manifest the vendor publishes.
    Manifest { url: String, field: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
// Read once the command runs a vendor's install step.
#[allow(dead_code)]
pub struct InstallStep {
    /// The vendor's program and its arguments.
    pub run: Vec<String>,
    /// What the step creates, in the person's home, so that removing the
    /// app can undo it.
    pub creates: Vec<String>,
}

/// A recipe as the command found it.
pub struct Found {
    pub name: String,
    pub path: PathBuf,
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
    pub person: PathBuf,
    pub shipped: PathBuf,
}

impl Places {
    pub fn new(person: PathBuf) -> Places {
        let shipped = std::env::var_os(SHIPPED_OVERRIDE)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(SHIPPED));
        Places { person, shipped }
    }

    /// The recipe of this name, or None when neither folder has one. A
    /// person's recipe that cannot be read is an error, never passed over.
    pub fn find(&self, name: &str) -> Result<Option<Found>, String> {
        check_name(name)?;
        let file = format!("{name}.toml");
        let person = self.person.join(&file);
        let shipped = self.shipped.join(&file);
        // Anything at the person's path is theirs, even a link that leads
        // nowhere: it is read, and refused if it cannot be, never passed over.
        let theirs = std::fs::symlink_metadata(&person).is_ok();
        let (path, mine, replaces) = match (theirs, shipped.is_file()) {
            (true, true) => (person, true, Some(shipped)),
            (true, false) => (person, true, None),
            (false, true) => (shipped, false, None),
            (false, false) => return Ok(None),
        };
        let recipe = load(&path)?;
        Ok(Some(Found {
            name: name.to_string(),
            path,
            recipe,
            mine,
            replaces,
        }))
    }
}

/// An app's name: what its recipe file, its folder, and its record are called.
pub fn check_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if first_ok && name.len() <= 64 && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
    {
        Ok(())
    } else {
        Err(format!(
            "{name:?} is not an app's name: use lowercase letters, digits, `.`, `_`, and `-`, starting with a letter or digit"
        ))
    }
}

pub fn load(path: &Path) -> Result<Recipe, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read the recipe {}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("the recipe {} is refused: {e}", path.display()))
}

pub fn parse(text: &str) -> Result<Recipe, String> {
    let recipe: Recipe = toml::from_str(text).map_err(|e| e.message().to_string())?;
    recipe.check_shape()?;
    Ok(recipe)
}

impl Recipe {
    /// What any recipe must hold, whether or not this version can install it.
    fn check_shape(&self) -> Result<(), String> {
        if self.description.trim().is_empty() || self.description.contains('\n') {
            return Err("`description` must be one line".into());
        }
        if self.version.is_empty() {
            return Err("`version` names no command".into());
        }
        match (&self.origin.github, &self.origin.url) {
            (Some(repository), None) => check_repository(repository)?,
            (None, Some(_)) => {}
            _ => return Err("`origin` must name one of `github` and `url`".into()),
        }
        if self.assets.is_empty() {
            return Err("`assets` names no file".into());
        }
        for (arch, file) in &self.assets {
            if !ARCHITECTURES.contains(&arch.as_str()) {
                return Err(format!(
                    "unknown architecture `{arch}` in `assets`, expected one of {}",
                    ARCHITECTURES.join(", ")
                ));
            }
            check_file_name(file).map_err(|e| format!("`assets.{arch}`: {e}"))?;
        }
        if let Checksum::Sums { file } = &self.checksum {
            check_file_name(file).map_err(|e| format!("`checksum.file`: {e}"))?;
        }
        for (name, target) in &self.links {
            check_name(name).map_err(|e| format!("`links`: {e}"))?;
            check_relative(target).map_err(|e| format!("`links.{name}`: {e}"))?;
        }
        Ok(())
    }

    /// Refuses what this version of the command cannot do yet. Each part
    /// left is named, so the person knows the recipe is not at fault.
    pub fn check_supported(&self) -> Result<(), String> {
        let not_yet = |what: String| Err(format!("{what} is not supported yet"));
        if self.format != Format::Tarball {
            return not_yet(format!("the format `{}`", self.format.name()));
        }
        if self.origin.url.is_some() {
            return not_yet("an origin other than GitHub (`origin.url`)".into());
        }
        if matches!(self.checksum, Checksum::Manifest { .. }) {
            return not_yet("a checksum from a JSON manifest (`checksum.source = \"manifest\"`)".into());
        }
        if self.install.is_some() {
            return not_yet("a vendor's install step (`[install]`)".into());
        }
        if self.desktop.is_some() {
            return not_yet("a launcher entry and icons (`[desktop]`)".into());
        }
        if self.links.is_empty() {
            return Err("a tarball's recipe must link at least one program (`links`)".into());
        }
        if !self.links.contains_key(&self.version[0]) {
            return Err(format!(
                "`version` starts with `{}`, which is not one of the programs in `links`",
                self.version[0]
            ));
        }
        Ok(())
    }

    /// The file to take for this machine.
    pub fn asset(&self, arch: &str) -> Result<&str, String> {
        self.assets
            .get(arch)
            .map(String::as_str)
            .ok_or_else(|| format!("the recipe names no file for this machine's architecture, {arch}"))
    }

    /// Each link's name and the file it points at, for this architecture.
    pub fn links_for(&self, arch: &str) -> BTreeMap<String, String> {
        self.links
            .iter()
            .map(|(name, target)| (name.clone(), target.replace("{arch}", arch)))
            .collect()
    }
}

fn check_repository(repository: &str) -> Result<(), String> {
    let ok_part = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    match repository.split_once('/') {
        Some((owner, name)) if ok_part(owner) && ok_part(name) => Ok(()),
        _ => Err(format!("`origin.github` must be `owner/name`, not {repository:?}")),
    }
}

fn check_file_name(file: &str) -> Result<(), String> {
    if file.is_empty() || file.contains('/') || file == "." || file == ".." || file.chars().any(char::is_control) {
        Err(format!("{file:?} is not a file's name"))
    } else {
        Ok(())
    }
}

fn check_relative(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    let plain = p.components().all(|c| matches!(c, std::path::Component::Normal(_)));
    if path.is_empty() || !plain {
        Err(format!("{path:?} must be a path inside the app's folder"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const CODEX: &str = include_str!("../recipes/codex.toml");

    #[test]
    fn the_shipped_codex_recipe_reads_and_is_supported() {
        let recipe = parse(CODEX).unwrap();
        recipe.check_supported().unwrap();
        assert_eq!(recipe.origin.github.as_deref(), Some("openai/codex"));
        assert_eq!(recipe.checksum, Checksum::GithubDigest {});
        assert!(!recipe.updates_itself);
        assert_eq!(
            recipe.asset("x86_64").unwrap(),
            "codex-x86_64-unknown-linux-musl.tar.gz"
        );
        assert_eq!(
            recipe.asset("aarch64").unwrap(),
            "codex-aarch64-unknown-linux-musl.tar.gz"
        );
        assert_eq!(recipe.links_for("x86_64")["codex"], "codex-x86_64-unknown-linux-musl");
        assert_eq!(recipe.version, ["codex", "--version"]);
    }

    #[test]
    fn an_unknown_key_is_refused_by_its_name() {
        for (text, key) in [
            (format!("homepage = \"https://example.org\"\n{CODEX}"), "homepage"),
            (CODEX.replace("[origin]\n", "[origin]\nbranch = \"main\"\n"), "branch"),
            (
                CODEX.replace(
                    "source = \"github-digest\"",
                    "source = \"github-digest\"\nalgorithm = \"sha256\"",
                ),
                "algorithm",
            ),
        ] {
            let error = parse(&text).unwrap_err();
            assert!(error.contains(&format!("`{key}`")), "{error}");
        }
    }

    #[test]
    fn a_missing_key_is_refused_by_its_name() {
        for key in ["description", "format", "updates_itself", "version"] {
            let text: String = CODEX
                .lines()
                .filter(|line| !line.starts_with(&format!("{key} =")))
                .map(|line| format!("{line}\n"))
                .collect();
            let error = parse(&text).unwrap_err();
            assert!(error.contains(&format!("`{key}`")), "{key}: {error}");
        }
        let error = parse(&CODEX.replace("source = \"github-digest\"", "")).unwrap_err();
        assert!(error.contains("`source`"), "{error}");
        let error = parse(&CODEX.replace("source = \"github-digest\"", "source = \"sums\"")).unwrap_err();
        assert!(error.contains("`file`"), "{error}");
    }

    #[test]
    fn an_unknown_architecture_is_refused_by_its_name() {
        let error = parse(&CODEX.replace("aarch64 =", "arm64 =")).unwrap_err();
        assert!(error.contains("`arm64`"), "{error}");
    }

    #[test]
    fn the_parts_left_for_later_are_refused_as_not_supported_yet() {
        for (change, what) in [
            (("format = \"tarball\"", "format = \"appimage\""), "`appimage`"),
            (("format = \"tarball\"", "format = \"binary\""), "`binary`"),
            (
                ("github = \"openai/codex\"", "url = \"https://example.org/releases\""),
                "`origin.url`",
            ),
            (
                (
                    "source = \"github-digest\"",
                    "source = \"manifest\"\nurl = \"https://example.org/m.json\"\nfield = \"sha\"",
                ),
                "manifest",
            ),
        ] {
            let recipe = parse(&CODEX.replace(change.0, change.1)).unwrap();
            let error = recipe.check_supported().unwrap_err();
            assert!(
                error.contains(what) && error.ends_with("is not supported yet"),
                "{error}"
            );
        }
        for (table, what) in [
            ("[install]\nrun = [\"x\"]\ncreates = []\n", "`[install]`"),
            ("[desktop]\nentry = \"x.desktop\"\n", "`[desktop]`"),
        ] {
            let recipe = parse(&format!("{CODEX}\n{table}")).unwrap();
            let error = recipe.check_supported().unwrap_err();
            assert!(
                error.contains(what) && error.ends_with("is not supported yet"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_signature_has_its_place_and_is_not_refused() {
        let recipe = parse(&format!("{CODEX}\n[signature]\nsigstore = \"x.sigstore\"\n")).unwrap();
        recipe.check_supported().unwrap();
        assert!(recipe.signature.is_some());
    }

    #[test]
    fn a_link_out_of_the_apps_folder_is_refused() {
        for target in ["../../.bashrc", "/usr/bin/sh", ""] {
            let text = CODEX.replace(
                "codex = \"codex-{arch}-unknown-linux-musl\"",
                &format!("codex = {target:?}"),
            );
            assert!(parse(&text).unwrap_err().contains("`links.codex`"), "{target}");
        }
    }

    #[test]
    fn a_name_cannot_reach_out_of_the_recipe_folder() {
        for name in ["../codex", "Codex", "", ".hidden", "a/b"] {
            assert!(check_name(name).is_err(), "{name}");
        }
        for name in ["codex", "claude-code", "t3-code", "app.2"] {
            check_name(name).unwrap();
        }
    }

    #[test]
    fn a_person_s_recipe_wins_and_says_so() {
        let dir = crate::testdir::TestDir::new();
        let (person, shipped) = (dir.path().join("person"), dir.path().join("shipped"));
        std::fs::create_dir_all(&person).unwrap();
        std::fs::create_dir_all(&shipped).unwrap();
        std::fs::write(shipped.join("codex.toml"), CODEX).unwrap();
        let places = Places {
            person: person.clone(),
            shipped: shipped.clone(),
        };
        let found = places.find("codex").unwrap().unwrap();
        assert_eq!(found.path, shipped.join("codex.toml"));
        assert!(found.replaces.is_none());
        assert!(found.describe().starts_with("Using CrowbarOS's recipe"));
        std::fs::write(person.join("codex.toml"), CODEX.replace("OpenAI's", "My")).unwrap();
        let found = places.find("codex").unwrap().unwrap();
        assert_eq!(found.path, person.join("codex.toml"));
        assert_eq!(found.replaces.as_deref(), Some(shipped.join("codex.toml").as_path()));
        assert!(found.describe().contains("takes the place of CrowbarOS's"));
        assert!(places.find("nothing").unwrap().is_none());
        std::fs::write(person.join("codex.toml"), "broken = ").unwrap();
        assert!(places.find("codex").is_err());
        std::fs::remove_file(person.join("codex.toml")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("gone.toml"), person.join("codex.toml")).unwrap();
        let error = places.find("codex").err().unwrap();
        assert!(error.contains("cannot read the recipe"), "{error}");
    }
}
