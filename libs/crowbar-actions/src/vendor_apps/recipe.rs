//! A recipe: one TOML file that describes one vendor app (ADR 0040, ADR 0065),
//! and where the command looks for it. `recipes/README.md` lists every key.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crowbar_ipc::root_helper::{RootAct, is_valid_xbps_package_name};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Where CrowbarOS's own recipes are, owned by root.
pub const SHIPPED: &str = "/usr/share/crowbaros/recipes";
/// Names another folder for the shipped recipes, for the tests alone: they
/// cannot write to /usr/share.
pub const SHIPPED_OVERRIDE: &str = "CROWBAR_INSTALL_SHIPPED_RECIPES";

/// The architectures a recipe may name a file for, as Rust names them.
pub const ARCHITECTURES: &[&str] = &["x86_64", "aarch64"];
/// What a machine's key in `assets` ends with when its file is for musl's
/// libc: `x86_64-musl`. A machine with musl takes that file where a recipe
/// names one, and its architecture's otherwise.
pub const MUSL: &str = "-musl";

/// Maximum packages declared in `[root] packages` (matches `crowbar-root-helper`).
pub const MAX_ROOT_PACKAGES: usize = 64;
/// Maximum total root acts in one recipe batch (matches `crowbar-root-helper`).
pub const MAX_ROOT_ACTS: usize = 32;
/// Maximum arguments in one explicit root command (matches `crowbar-root-helper`).
pub const MAX_ROOT_COMMAND_ARGS: usize = 256;
/// Maximum bytes in one argument or working directory of a root command.
pub const MAX_ROOT_COMMAND_ARG_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// One line that says what the app is.
    pub description: String,
    pub format: Format,
    /// Whether the app keeps itself up to date, so `--update` leaves it.
    pub updates_itself: bool,
    /// The command that prints the app's version. Its first word is one of
    /// the programs in `links`. An AppImage names none: its version is read
    /// from its launcher entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub version: Vec<String>,
    pub origin: Origin,
    /// The file to take from a release, for each machine: an architecture,
    /// or one with musl's libc, `<arch>-musl`.
    pub assets: BTreeMap<String, String>,
    pub checksum: Checksum,
    /// The programs linked into `~/.local/bin`: each name, and the file in
    /// the app's folder it points at. `{arch}` stands for the architecture.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub links: BTreeMap<String, String>,
    /// The vendor's own install step, run after the download is checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<InstallStep>,
    /// What the app's launcher entry and icons are made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop: Option<Desktop>,
    /// Privileged system acts run through Base's root helper behind one Fulcrum
    /// ask (ADR 0054). When omitted, the recipe runs solely as the person with
    /// no root and no ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<RootSteps>,
    /// The place for the signature a release carries. It is read, and no
    /// signature is checked yet: each install says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<toml::Table>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// A tar archive compressed with gzip, unpacked into the app's folder.
    Tarball,
    /// An AppImage, kept whole and mounted with FUSE.
    Appimage,
    /// One program, plain or compressed with zstd.
    Binary,
    /// A Debian package from a vendor's apt repository: its files, and none
    /// of its scripts, unpacked into the app's folder.
    Deb,
}

impl Format {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tarball => "tarball",
            Self::Appimage => "appimage",
            Self::Binary => "binary",
            Self::Deb => "deb",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    /// A GitHub repository, `owner/name`, whose releases the app comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<String>,
    /// A vendor's own site, for an app not released on GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// A vendor's apt repository, for an app it publishes as a `.deb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apt: Option<String>,
    /// The apt repository's suite, such as `stable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suite: Option<String>,
    /// The apt repository's component, such as `main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    /// The package to take from the apt repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// A vendor's folder of release manifests, one for each machine, each
    /// a JSON object that gives the latest version, its file's address,
    /// and the file's checksum. `assets` names each machine's manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifests: Option<String>,
    /// The file on a vendor's site that holds the latest version, a path
    /// under `url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// Where GitHub's API answers. Only the tests name another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    /// One release, by its tag, in place of the latest. On a vendor's site,
    /// its version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "source", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Checksum {
    /// GitHub's own SHA-256 of the release file.
    GithubDigest {},
    /// A file of checksums in the same release, one `<sha256>  <file>` a line.
    Sums { file: String },
    /// A named field in a JSON manifest in the same release.
    Manifest { file: String, field: Field },
    /// The SHA-256 an apt repository's index gives the package.
    Apt {},
    /// The SHA-512, or SHA-256, the machine's release manifest gives the
    /// file, from `origin.manifests`.
    Manifests {},
}

/// Where in a JSON manifest the SHA-256 is: keys joined by `.`, the same
/// for every machine or one for each machine the recipe names a file for.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Field {
    One(String),
    ByMachine(BTreeMap<String, String>),
}

impl Field {
    pub fn for_machine(&self, machine: &str) -> Result<&str, String> {
        match self {
            Field::One(field) => Ok(field),
            Field::ByMachine(fields) => fields
                .get(machine)
                .map(String::as_str)
                .ok_or_else(|| format!("`checksum.field` names no field for {machine}")),
        }
    }
}

/// What an app's launcher entry and icons are made from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Desktop {
    /// The launcher entry to take: for an AppImage, one at its top; for a
    /// `.deb`, one in its `usr/share/applications`. Needed only where there
    /// is more than one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// For a `.deb` that keeps its icons outside the hicolor theme, where
    /// each size is in the app's folder: a path in which `{size}` stands
    /// for the edge, such as `opt/google/chrome/product_logo_{size}.png`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icons: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallStep {
    /// The vendor's program, a file in the app's folder, and its arguments.
    /// `{version}` stands for the release's version.
    pub run: Vec<String>,
    /// What the step creates, as paths from the person's home, so that
    /// removing the app can undo it.
    pub creates: Vec<String>,
}

fn default_root_cwd() -> String {
    "/".to_string()
}

/// One explicit root command (`argv` and working directory, never a shell
/// string) executed by Base's root helper behind Fulcrum's ask (ADR 0054).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootCommand {
    pub argv: Vec<String>,
    #[serde(default = "default_root_cwd")]
    pub cwd: String,
}

/// Maximum bytes in a release tag substituted into `[root]` command arguments.
pub const MAX_ROOT_VERSION_BYTES: usize = 64;

/// Validates an upstream release tag before substituting `{version}` into any
/// `[root]` command argument.
pub fn check_root_version_tag(tag: &str) -> Result<(), String> {
    if tag.is_empty() || tag.len() > MAX_ROOT_VERSION_BYTES {
        return Err(format!(
            "release tag {tag:?} is not safe for a root command (must be 1..={MAX_ROOT_VERSION_BYTES} bytes)"
        ));
    }
    if tag.starts_with('-') || tag.starts_with('.') || tag.contains("..") {
        return Err(format!(
            "release tag {tag:?} is not safe for a root command (must not start with '-' or '.' or contain '..')"
        ));
    }
    if !tag
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
    {
        return Err(format!(
            "release tag {tag:?} is not safe for a root command (only [A-Za-z0-9._+-] allowed)"
        ));
    }
    Ok(())
}

impl RootCommand {
    /// Whether any argument contains `{version}`.
    pub fn uses_version(&self) -> bool {
        self.argv.iter().any(|a| a.contains("{version}"))
    }

    /// Expands `{version}` placeholders in `argv` (re-validating the tag and
    /// expanded command) and converts into a wire [`RootAct::Command`].
    pub fn to_root_act(&self, version: Option<&str>) -> Result<RootAct, String> {
        let expanded = match version {
            Some(v) => self.expanded(v)?,
            None => {
                check_root_command(self)?;
                self.clone()
            }
        };
        Ok(RootAct::Command {
            argv: expanded.argv,
            cwd: expanded.cwd,
        })
    }

    /// Returns a validated copy with `{version}` expanded in `argv`.
    pub fn expanded(&self, version: &str) -> Result<Self, String> {
        if self.uses_version() {
            check_root_version_tag(version)?;
        }
        let expanded = Self {
            argv: self.argv.iter().map(|a| with_version(a, version)).collect(),
            cwd: self.cwd.clone(),
        };
        check_root_command(&expanded)?;
        Ok(expanded)
    }
}

/// Privileged acts a recipe declares for Base's root helper behind one ask.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootSteps {
    /// Void XBPS packages to install via `software install` before installing
    /// the vendor app.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<String>,
    /// Explicit root commands to run in order during install/update.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub install: Vec<RootCommand>,
    /// Explicit root commands to run in order during remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<RootCommand>,
}

impl RootSteps {
    /// Ordered list of privileged acts to run behind one ask during install or
    /// update, validating `{version}` expansion and every resulting command.
    pub fn install_acts(&self, version: &str) -> Result<Vec<RootAct>, String> {
        let mut acts = Vec::with_capacity(usize::from(!self.packages.is_empty()) + self.install.len());
        if !self.packages.is_empty() {
            acts.push(RootAct::Action {
                thing: "software".to_string(),
                act: "install".to_string(),
                args: json!({ "packages": self.packages }),
            });
        }
        for cmd in &self.install {
            acts.push(cmd.to_root_act(Some(version))?);
        }
        Ok(acts)
    }

    /// Expanded remove commands recorded at install time so removal works even
    /// if the recipe changes later, validating `{version}` expansion and every
    /// resulting command.
    pub fn expanded_remove(&self, version: &str) -> Result<Vec<RootCommand>, String> {
        self.remove.iter().map(|cmd| cmd.expanded(version)).collect()
    }
}

/// Folders of the home that hold more than one app's files, which no
/// install step may claim as its own.
const SHARED: &[&str] = &[
    ".cache",
    ".config",
    ".local",
    ".local/bin",
    ".local/lib",
    ".local/share",
    ".local/share/applications",
    ".local/share/icons",
    ".local/state",
];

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
        match (self.format, self.version.is_empty()) {
            (Format::Appimage, false) => {
                return Err(
                    "an AppImage's version is read from its launcher entry, so its recipe names no `version`".into(),
                );
            }
            (Format::Appimage, true) | (_, false) => {}
            (_, true) => return Err("`version` names no command".into()),
        }
        let origin = &self.origin;
        let apt_keys = [
            ("suite", &origin.suite),
            ("component", &origin.component),
            ("package", &origin.package),
        ];
        if origin.apt.is_none()
            && let Some((key, _)) = apt_keys.iter().find(|(_, value)| value.is_some())
        {
            return Err(format!("`origin.{key}` is for an apt repository (`origin.apt`)"));
        }
        let manifests = origin.manifests.is_some();
        if manifests && (origin.github.is_some() || origin.url.is_some() || origin.apt.is_some()) {
            return Err("`origin` must name one of `github`, `url`, `apt`, and `manifests`".into());
        }
        match (&origin.github, &origin.url, &origin.apt) {
            (None, None, None) => {
                let Some(folder) = &origin.manifests else {
                    return Err("`origin` must name one of `github`, `url`, `apt`, and `manifests`".into());
                };
                check_site(folder).map_err(|e| e.replace("`origin.url`", "`origin.manifests`"))?;
                if origin.api.is_some() || origin.latest.is_some() {
                    return Err("`origin.api` and `origin.latest` are not for release manifests".into());
                }
                if origin.tag.is_some() {
                    return Err("`origin.tag` is not for release manifests, which name only the latest release".into());
                }
            }
            (None, None, Some(apt)) => {
                check_site(apt).map_err(|e| e.replace("`origin.url`", "`origin.apt`"))?;
                for (key, value) in apt_keys {
                    let value = value
                        .as_deref()
                        .ok_or_else(|| format!("`origin.apt` needs `origin.{key}`"))?;
                    check_apt_word(value).map_err(|e| format!("`origin.{key}`: {e}"))?;
                }
                if origin.api.is_some() || origin.latest.is_some() {
                    return Err("`origin.api` and `origin.latest` are not for an apt repository".into());
                }
            }
            (Some(repository), None, None) => check_repository(repository)?,
            (None, Some(url), None) => {
                check_site(url)?;
                if origin.api.is_some() {
                    return Err("`origin.api` is for GitHub, not a vendor's site".into());
                }
                match &origin.latest {
                    Some(latest) => check_site_path(latest).map_err(|e| format!("`origin.latest`: {e}"))?,
                    None if origin.tag.is_none() => {
                        return Err("`origin.url` needs `origin.latest`, the file that names the latest version, or `origin.tag`".into());
                    }
                    None => {}
                }
            }
            _ => return Err("`origin` must name one of `github`, `url`, `apt`, and `manifests`".into()),
        }
        // A `.deb` comes from an apt repository, and is checked against its
        // index, and nothing else is.
        let apt = origin.apt.is_some();
        if apt != (self.format == Format::Deb) {
            return Err(
                "a `.deb` (`format = \"deb\"`) comes from an apt repository (`origin.apt`), and only a `.deb` does"
                    .into(),
            );
        }
        if apt != (self.checksum == Checksum::Apt {}) {
            return Err(
                "an apt repository's package is checked against its index (`checksum.source = \"apt\"`), and only such a package is".into(),
            );
        }
        if manifests != (self.checksum == Checksum::Manifests {}) {
            return Err(
                "a file named by release manifests is checked against the manifest (`checksum.source = \"manifests\"`), and only such a file is".into(),
            );
        }
        if self.format == Format::Deb && self.updates_itself {
            return Err("a `.deb` does not update itself (`updates_itself = false`)".into());
        }
        if self.format == Format::Deb && self.install.is_some() {
            return Err(
                "a `.deb`'s recipe names no install step (`[install]`): none of a package's scripts run".into(),
            );
        }
        if self.desktop.as_ref().is_some_and(|d| d.icons.is_some()) && self.format != Format::Deb {
            return Err("`desktop.icons` is for a `.deb`, whose icons are files in the app's folder".into());
        }
        if origin.github.is_some() && origin.latest.is_some() {
            return Err("`origin.latest` is for a vendor's site (`origin.url`)".into());
        }
        // On GitHub a release's file is named; on a vendor's site it is a
        // path under the site; in an apt repository it is the package's
        // Debian architecture; in a folder of release manifests it is the
        // machine's manifest, a path under the folder.
        let check_file = |file: &str| match (&origin.url, apt) {
            (_, true) => check_apt_word(file),
            (Some(_), false) => check_site_path(file),
            (None, false) if manifests => check_site_path(file),
            (None, false) => check_file_name(file),
        };
        if self.assets.is_empty() {
            return Err("`assets` names no file".into());
        }
        for (machine, file) in &self.assets {
            let arch = machine.strip_suffix(MUSL).unwrap_or(machine);
            if !ARCHITECTURES.contains(&arch) {
                return Err(format!(
                    "unknown architecture `{machine}` in `assets`, expected one of {}, each with `{MUSL}` or without",
                    ARCHITECTURES.join(", ")
                ));
            }
            check_file(file).map_err(|e| format!("`assets.{machine}`: {e}"))?;
        }
        match &self.checksum {
            Checksum::GithubDigest {} | Checksum::Apt {} | Checksum::Manifests {} => {}
            Checksum::Sums { file } => check_file(file).map_err(|e| format!("`checksum.file`: {e}"))?,
            Checksum::Manifest { file, field } => {
                check_file(file).map_err(|e| format!("`checksum.file`: {e}"))?;
                let fields: Vec<(&str, &str)> = match field {
                    Field::One(field) => vec![("", field)],
                    Field::ByMachine(fields) => {
                        if let Some(machine) = self.assets.keys().find(|m| !fields.contains_key(*m)) {
                            return Err(format!("`checksum.field` names no field for `{machine}`"));
                        }
                        if let Some(machine) = fields.keys().find(|m| !self.assets.contains_key(*m)) {
                            return Err(format!(
                                "`checksum.field.{machine}` is for a machine `assets` names no file for"
                            ));
                        }
                        fields.iter().map(|(m, f)| (m.as_str(), f.as_str())).collect()
                    }
                };
                for (machine, field) in fields {
                    if field.is_empty() || field.split('.').any(str::is_empty) {
                        let key = if machine.is_empty() {
                            String::new()
                        } else {
                            format!(".{machine}")
                        };
                        return Err(format!(
                            "`checksum.field{key}` must be keys joined by `.`, not {field:?}"
                        ));
                    }
                }
            }
        }
        if let Some(entry) = self.desktop.as_ref().and_then(|d| d.entry.as_deref()) {
            check_file_name(entry).map_err(|e| format!("`desktop.entry`: {e}"))?;
            if !entry.ends_with(".desktop") {
                return Err(format!("`desktop.entry`: {entry:?} is not a launcher entry's name"));
            }
        }
        if let Some(icons) = self.desktop.as_ref().and_then(|d| d.icons.as_deref()) {
            check_relative(icons).map_err(|e| format!("`desktop.icons`: {e}"))?;
            if !icons.contains("{size}") {
                return Err(format!(
                    "`desktop.icons`: {icons:?} has no `{{size}}` for the icon's edge"
                ));
            }
        }
        for (name, target) in &self.links {
            check_name(name).map_err(|e| format!("`links`: {e}"))?;
            check_relative(target).map_err(|e| format!("`links.{name}`: {e}"))?;
        }
        if let Some(step) = &self.install {
            let Some(program) = step.run.first() else {
                return Err("`install.run` names no program".into());
            };
            check_relative(program).map_err(|e| format!("`install.run`: {e}"))?;
            if step.creates.is_empty() {
                return Err(
                    "`install.creates` names nothing: list what the step makes, so removing the app can undo it".into(),
                );
            }
            for path in &step.creates {
                check_creates(path)?;
            }
        }
        if let Some(root) = &self.root {
            check_root_steps(root)?;
        }
        Ok(())
    }

    /// Validates both shape and support rules for a recipe constructed in memory.
    pub fn validate(&self) -> Result<(), String> {
        self.check_shape()?;
        self.check_supported()
    }

    /// Whether this recipe declares any privileged acts for the root helper.
    pub fn needs_root(&self) -> bool {
        self.root.is_some()
    }

    /// Ordered list of root acts to run behind one ask during install or update.
    pub fn install_root_acts(&self, version: &str) -> Result<Vec<RootAct>, String> {
        match &self.root {
            Some(r) => r.install_acts(version),
            None => Ok(Vec::new()),
        }
    }

    /// Expanded root remove commands to persist in `.crowbar-install.json`.
    pub fn remove_root_commands(&self, version: &str) -> Result<Vec<RootCommand>, String> {
        match &self.root {
            Some(r) => r.expanded_remove(version),
            None => Ok(Vec::new()),
        }
    }

    /// Human-readable origin summary for listing and details views.
    pub fn origin_summary(&self) -> String {
        if let Some(repo) = &self.origin.github {
            format!("github:{repo}")
        } else if let Some(url) = &self.origin.url {
            url.clone()
        } else if let Some(folder) = &self.origin.manifests {
            folder.clone()
        } else if let Some(apt) = &self.origin.apt {
            let pkg = self.origin.package.as_deref().unwrap_or("");
            if pkg.is_empty() {
                apt.clone()
            } else {
                format!("{apt} ({pkg})")
            }
        } else {
            String::new()
        }
    }

    /// Renders this recipe as canonical TOML in the same layout as CrowbarOS's
    /// shipped recipes.
    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("description = {}\n", toml_str(&self.description)));
        out.push_str(&format!("format = {}\n", toml_str(self.format.as_str())));
        out.push_str(&format!("updates_itself = {}\n", self.updates_itself));
        if !self.version.is_empty() {
            out.push_str(&format!("version = {}\n", toml_str_array(&self.version)));
        }

        out.push_str("\n[origin]\n");
        if let Some(v) = &self.origin.github {
            out.push_str(&format!("github = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.url {
            out.push_str(&format!("url = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.apt {
            out.push_str(&format!("apt = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.suite {
            out.push_str(&format!("suite = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.component {
            out.push_str(&format!("component = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.package {
            out.push_str(&format!("package = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.manifests {
            out.push_str(&format!("manifests = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.latest {
            out.push_str(&format!("latest = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.api {
            out.push_str(&format!("api = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.tag {
            out.push_str(&format!("tag = {}\n", toml_str(v)));
        }

        out.push_str("\n[assets]\n");
        for (k, v) in &self.assets {
            out.push_str(&format!("{} = {}\n", toml_key(k), toml_str(v)));
        }

        out.push_str("\n[checksum]\n");
        match &self.checksum {
            Checksum::GithubDigest {} => out.push_str("source = \"github-digest\"\n"),
            Checksum::Apt {} => out.push_str("source = \"apt\"\n"),
            Checksum::Manifests {} => out.push_str("source = \"manifests\"\n"),
            Checksum::Sums { file } => {
                out.push_str("source = \"sums\"\n");
                out.push_str(&format!("file = {}\n", toml_str(file)));
            }
            Checksum::Manifest { file, field } => {
                out.push_str("source = \"manifest\"\n");
                out.push_str(&format!("file = {}\n", toml_str(file)));
                match field {
                    Field::One(f) => out.push_str(&format!("field = {}\n", toml_str(f))),
                    Field::ByMachine(map) => {
                        out.push_str("\n[checksum.field]\n");
                        for (k, v) in map {
                            out.push_str(&format!("{} = {}\n", toml_key(k), toml_str(v)));
                        }
                    }
                }
            }
        }

        if !self.links.is_empty() {
            out.push_str("\n[links]\n");
            for (k, v) in &self.links {
                out.push_str(&format!("{} = {}\n", toml_key(k), toml_str(v)));
            }
        }

        if let Some(step) = &self.install {
            out.push_str("\n[install]\n");
            out.push_str(&format!("run = {}\n", toml_str_array(&step.run)));
            out.push_str(&format!("creates = {}\n", toml_str_array(&step.creates)));
        }

        if let Some(desktop) = &self.desktop {
            out.push_str("\n[desktop]\n");
            if let Some(entry) = &desktop.entry {
                out.push_str(&format!("entry = {}\n", toml_str(entry)));
            }
            if let Some(icons) = &desktop.icons {
                out.push_str(&format!("icons = {}\n", toml_str(icons)));
            }
        }

        if let Some(root) = &self.root {
            if !root.packages.is_empty() {
                out.push_str("\n[root]\n");
                out.push_str(&format!("packages = {}\n", toml_str_array(&root.packages)));
            }
            for cmd in &root.install {
                out.push_str("\n[[root.install]]\n");
                out.push_str(&format!("argv = {}\n", toml_str_array(&cmd.argv)));
                if cmd.cwd != "/" {
                    out.push_str(&format!("cwd = {}\n", toml_str(&cmd.cwd)));
                }
            }
            for cmd in &root.remove {
                out.push_str("\n[[root.remove]]\n");
                out.push_str(&format!("argv = {}\n", toml_str_array(&cmd.argv)));
                if cmd.cwd != "/" {
                    out.push_str(&format!("cwd = {}\n", toml_str(&cmd.cwd)));
                }
            }
        }

        if let Some(sig) = &self.signature
            && !sig.is_empty()
        {
            out.push_str("\n[signature]\n");
            for (k, v) in sig {
                if let Some(formatted) = toml_inline_value(v) {
                    out.push_str(&format!("{} = {formatted}\n", toml_key(k)));
                }
            }
        }

        out
    }
}

fn toml_inline_value(v: &toml::Value) -> Option<String> {
    match v {
        toml::Value::String(s) => Some(toml_str(s)),
        toml::Value::Integer(i) => Some(i.to_string()),
        toml::Value::Float(f) if f.is_finite() => Some(f.to_string()),
        toml::Value::Boolean(b) => Some(b.to_string()),
        toml::Value::Datetime(dt) => Some(dt.to_string()),
        toml::Value::Array(items) => {
            let parts: Option<Vec<String>> = items.iter().map(toml_inline_value).collect();
            Some(format!("[{}]", parts?.join(", ")))
        }
        toml::Value::Table(map) => {
            let mut parts = Vec::with_capacity(map.len());
            for (k, val) in map {
                parts.push(format!("{} = {}", toml_key(k), toml_inline_value(val)?));
            }
            Some(format!("{{ {} }}", parts.join(", ")))
        }
        toml::Value::Float(_) => None,
    }
}

/// Validates a `[root]` section against the root helper's bounds and rules.
pub fn check_root_steps(root: &RootSteps) -> Result<(), String> {
    if root.packages.is_empty() && root.install.is_empty() && root.remove.is_empty() {
        return Err("`[root]` names no packages or root commands".into());
    }
    if root.packages.len() > MAX_ROOT_PACKAGES {
        return Err(format!(
            "`root.packages` names more than {MAX_ROOT_PACKAGES} Void packages"
        ));
    }
    for pkg in &root.packages {
        if !is_valid_xbps_package_name(pkg) {
            return Err(format!("`root.packages`: {pkg:?} is not a valid Void package name"));
        }
    }
    let install_count = usize::from(!root.packages.is_empty()) + root.install.len();
    if install_count > MAX_ROOT_ACTS {
        return Err(format!(
            "`root` has {install_count} install acts, more than the root helper's limit of {MAX_ROOT_ACTS}"
        ));
    }
    if root.remove.len() > MAX_ROOT_ACTS {
        return Err(format!(
            "`root.remove` has {} acts, more than the root helper's limit of {MAX_ROOT_ACTS}",
            root.remove.len()
        ));
    }
    for (i, cmd) in root.install.iter().enumerate() {
        check_root_command(cmd).map_err(|e| format!("`root.install[{i}]`: {e}"))?;
    }
    for (i, cmd) in root.remove.iter().enumerate() {
        check_root_command(cmd).map_err(|e| format!("`root.remove[{i}]`: {e}"))?;
    }
    Ok(())
}

/// Validates one explicit root command (`argv` and `cwd`).
pub fn check_root_command(cmd: &RootCommand) -> Result<(), String> {
    let Some(program) = cmd.argv.first() else {
        return Err("`argv` must name a program".into());
    };
    if cmd.argv.len() > MAX_ROOT_COMMAND_ARGS {
        return Err(format!("`argv` has more than {MAX_ROOT_COMMAND_ARGS} arguments"));
    }
    if program.is_empty() || program.chars().any(char::is_control) {
        return Err("`argv[0]` must be a non-empty program name or absolute path".into());
    }
    if program.contains("{version}") {
        return Err("`argv[0]` must not substitute `{version}`".into());
    }
    if !program.starts_with('/') && (program.contains('/') || program == "." || program == "..") {
        return Err(format!(
            "`argv[0]` ({program:?}) must be an absolute path or a plain program name"
        ));
    }
    for arg in &cmd.argv {
        if arg.len() > MAX_ROOT_COMMAND_ARG_BYTES {
            return Err(format!("an argument exceeds {MAX_ROOT_COMMAND_ARG_BYTES} bytes"));
        }
        if arg.contains('\0') {
            return Err("`argv` must not contain NUL bytes".into());
        }
    }
    if !cmd.cwd.starts_with('/') || cmd.cwd.len() > MAX_ROOT_COMMAND_ARG_BYTES || cmd.cwd.contains('\0') {
        return Err(format!("`cwd` ({:?}) must be an absolute path", cmd.cwd));
    }
    Ok(())
}

fn toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_key(k: &str) -> String {
    if !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        k.to_string()
    } else {
        toml_str(k)
    }
}

fn toml_str_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&toml_str(item));
    }
    out.push(']');
    out
}

impl Recipe {
    /// Refuses what this version of the command cannot do yet. Each part
    /// left is named, so the person knows the recipe is not at fault.
    pub fn check_supported(&self) -> Result<(), String> {
        let not_yet = |what: String| Err(format!("{what} is not supported yet"));
        if self.format == Format::Appimage {
            if !self.links.is_empty() {
                return Err("an AppImage's recipe links no program: the app starts from its launcher entry".into());
            }
            if self.install.is_some() {
                return Err(
                    "an AppImage's recipe names no install step (`[install]`): the AppImage is kept whole".into(),
                );
            }
            return Ok(());
        }
        if self.desktop.is_some() && self.format != Format::Deb {
            return not_yet("a launcher entry and icons for a tarball or a bare binary (`[desktop]`)".into());
        }
        let program = &self.version[0];
        match &self.install {
            None if self.links.is_empty() => {
                Err("a recipe must link at least one program (`links`), or name an install step (`[install]`)".into())
            }
            None if !self.links.contains_key(program) => Err(format!(
                "`version` starts with `{program}`, which is not one of the programs in `links`"
            )),
            Some(step) if !self.links.contains_key(program) && !step.makes_program(program) => Err(format!(
                "`version` starts with `{program}`, which is neither one of the programs in `links` nor .local/bin/{program} in `install.creates`"
            )),
            _ => Ok(()),
        }
    }

    /// The machine this one is, as `assets` names it: `<arch>-musl` with
    /// musl's libc where the recipe names a file for that, else `<arch>`.
    pub fn machine(&self, arch: &str, musl: bool) -> Result<String, String> {
        if musl && self.format == Format::Deb {
            return Err(
                "a Debian package is built for glibc, not musl, so it is not installed on a musl system".into(),
            );
        }
        let musl_key = format!("{arch}{MUSL}");
        if musl && self.assets.contains_key(&musl_key) {
            Ok(musl_key)
        } else if self.assets.contains_key(arch) {
            Ok(arch.to_string())
        } else {
            Err(format!(
                "the recipe names no file for this machine's architecture, {arch}"
            ))
        }
    }

    /// The file to take for this machine.
    pub fn asset(&self, arch: &str) -> Result<&str, String> {
        self.assets
            .get(arch)
            .map(String::as_str)
            .ok_or_else(|| format!("the recipe names no file for this machine's architecture, {arch}"))
    }

    /// The name of the file to take for this machine from the release of
    /// this version.
    pub fn asset_of(&self, machine: &str, version: &str) -> Result<String, String> {
        Ok(with_version(self.asset(machine)?, version))
    }

    /// Each link's name and the file it points at, for this architecture.
    pub fn links_for(&self, arch: &str) -> BTreeMap<String, String> {
        self.links
            .iter()
            .map(|(name, target)| (name.clone(), target.replace("{arch}", arch)))
            .collect()
    }
}

impl InstallStep {
    /// Whether the step makes `~/.local/bin/<program>`.
    pub fn makes_program(&self, program: &str) -> bool {
        makes_program(&self.creates, program)
    }
}

/// Whether what an install step creates holds `~/.local/bin/<program>`.
pub fn makes_program(creates: &[String], program: &str) -> bool {
    creates.iter().any(|path| *path == format!(".local/bin/{program}"))
}

/// A path an install step makes, from the home, as `install.creates` and
/// an install's record name it. It is written one way only, so it is
/// compared, and removed, as it is written: parts joined by single `/`,
/// none `.` or `..`, and no `/` at either end. It is under `.local` or
/// `.cache`, and is not a folder other apps share.
pub fn check_creates(path: &str) -> Result<(), String> {
    let plain = !path.is_empty()
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    if !plain {
        return Err(format!(
            "`install.creates` names {path:?}: a path from the home is written plainly, its parts joined \
             by single `/`, with no `.` or `..` part and no `/` at either end"
        ));
    }
    let under = |folder: &str| path == folder || path.starts_with(&format!("{folder}/"));
    if SHARED.contains(&path) || under(".local/share/crowbaros") || under(".config/crowbaros") {
        return Err(format!(
            "`install.creates` names {path}, which holds more than this app's files"
        ));
    }
    if !path.starts_with(".local/") && !path.starts_with(".cache/") {
        return Err(format!(
            "`install.creates` names {path}: a step's files must be under .local or .cache, \
             where the home keeps programs, their data, their state, and their caches"
        ));
    }
    Ok(())
}

/// `{version}` in a recipe's text stands for the release's version.
pub fn with_version(text: &str, version: &str) -> String {
    text.replace("{version}", version)
}

fn check_site(url: &str) -> Result<(), String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    match rest {
        Some(rest)
            if !rest.is_empty()
                && !rest.contains(['?', '#'])
                && !rest.chars().any(|c| c.is_whitespace() || c.is_control()) =>
        {
            Ok(())
        }
        _ => Err(format!("`origin.url` must be a site's address, not {url:?}")),
    }
}

/// A path under a vendor's site: plain parts, with nothing that would
/// change the address asked.
fn check_site_path(path: &str) -> Result<(), String> {
    check_relative(path)?;
    if path
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || "?#%\\".contains(c))
    {
        return Err(format!("{path:?} is not a path under the site"));
    }
    Ok(())
}

/// A word of an apt repository's address or index: a suite, a component,
/// a package, or an architecture. Plain characters only, so nothing changes
/// the address asked.
fn check_apt_word(word: &str) -> Result<(), String> {
    let plain = word.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    if word.is_empty() || word.starts_with('.') || !plain {
        Err(format!("{word:?} is not a word an apt repository names"))
    } else {
        Ok(())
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

    pub const CODEX: &str = include_str!("../../recipes/codex.toml");
    pub const T3_CODE: &str = include_str!("../../recipes/t3-code.toml");

    pub const CLAUDE_CODE: &str = include_str!("../../recipes/claude-code.toml");
    pub const GOOGLE_CHROME: &str = include_str!("../../recipes/google-chrome.toml");
    pub const ANTIGRAVITY_CLI: &str = include_str!("../../recipes/antigravity-cli.toml");

    const MANIFESTS: &str =
        "manifests = \"https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests\"";

    #[test]
    fn the_shipped_antigravity_cli_recipe_reads_and_is_supported() {
        let recipe = parse(ANTIGRAVITY_CLI).unwrap();
        recipe.check_supported().unwrap();
        assert_eq!(recipe.format, Format::Tarball);
        assert_eq!(recipe.checksum, Checksum::Manifests {});
        assert!(recipe.updates_itself);
        assert!(recipe.install.is_none());
        assert_eq!(recipe.machine("x86_64", false).unwrap(), "x86_64");
        assert_eq!(recipe.machine("aarch64", true).unwrap(), "aarch64-musl");
        assert_eq!(recipe.asset("x86_64").unwrap(), "linux_amd64.json");
        assert_eq!(recipe.asset("x86_64-musl").unwrap(), "linux_amd64_musl.json");
        assert_eq!(recipe.links_for("x86_64")["agy"], "antigravity");
        assert_eq!(
            recipe.origin_summary(),
            "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests"
        );
        assert_eq!(parse(&recipe.to_toml()).unwrap(), recipe);
    }

    #[test]
    fn release_manifests_are_checked_against_themselves_and_name_only_the_latest() {
        for (from, to, what) in [
            (
                "source = \"manifests\"",
                "source = \"github-digest\"",
                "checked against the manifest",
            ),
            (MANIFESTS, "manifests = \"ftp://example.org\"", "`origin.manifests`"),
            (
                MANIFESTS,
                "manifests = \"https://example.org/m?x=1\"",
                "`origin.manifests`",
            ),
            (
                MANIFESTS,
                "manifests = \"https://example.org\"\nurl = \"https://example.org\"",
                "one of `github`, `url`, `apt`, and `manifests`",
            ),
            (
                MANIFESTS,
                "manifests = \"https://example.org\"\ntag = \"1.5.25\"",
                "`origin.tag` is not for release manifests",
            ),
            (
                MANIFESTS,
                "manifests = \"https://example.org\"\nlatest = \"latest\"",
                "not for release manifests",
            ),
            (
                "x86_64 = \"linux_amd64.json\"",
                "x86_64 = \"../linux_amd64.json\"",
                "`assets.x86_64`",
            ),
            (
                "x86_64 = \"linux_amd64.json\"",
                "x86_64 = \"linux_amd64.json?x=1\"",
                "`assets.x86_64`",
            ),
        ] {
            assert!(ANTIGRAVITY_CLI.contains(from), "{from}");
            let error = parse(&ANTIGRAVITY_CLI.replace(from, to)).unwrap_err();
            assert!(error.contains(what), "{to}: {error}");
        }
        // Only a file from release manifests is checked against one.
        let codex = CODEX.replace("source = \"github-digest\"", "source = \"manifests\"");
        assert!(parse(&codex).unwrap_err().contains("checked against the manifest"));
        // A manifest's folder may hold each machine's manifest in a folder of its own.
        parse(&ANTIGRAVITY_CLI.replace("\"linux_amd64.json\"", "\"linux/amd64.json\"")).unwrap();
    }

    #[test]
    fn the_shipped_google_chrome_recipe_reads_and_is_supported() {
        let recipe = parse(GOOGLE_CHROME).unwrap();
        recipe.check_supported().unwrap();
        assert_eq!(recipe.format, Format::Deb);
        assert_eq!(recipe.checksum, Checksum::Apt {});
        assert!(!recipe.updates_itself);
        assert_eq!(
            recipe.origin.apt.as_deref(),
            Some("https://dl.google.com/linux/chrome/deb")
        );
        assert_eq!(recipe.origin.package.as_deref(), Some("google-chrome-stable"));
        assert_eq!(recipe.asset("x86_64").unwrap(), "amd64");
        assert_eq!(recipe.asset("aarch64").unwrap(), "arm64");
        assert_eq!(
            recipe.links_for("x86_64")["google-chrome"],
            "opt/google/chrome/google-chrome"
        );
        let desktop = recipe.desktop.unwrap();
        assert_eq!(desktop.entry.as_deref(), Some("google-chrome.desktop"));
        assert_eq!(
            desktop.icons.as_deref(),
            Some("opt/google/chrome/product_logo_{size}.png")
        );
    }

    #[test]
    fn a_deb_comes_from_an_apt_repository_checked_against_its_index_and_nothing_else_does() {
        for (from, to, what) in [
            ("format = \"deb\"", "format = \"tarball\"", "only a `.deb` does"),
            (
                "source = \"apt\"",
                "source = \"github-digest\"",
                "checked against its index",
            ),
            ("suite = \"stable\"\n", "", "needs `origin.suite`"),
            (
                "package = \"google-chrome-stable\"",
                "package = \"../x\"",
                "`origin.package`",
            ),
            (
                "component = \"main\"",
                "component = \"main/../x\"",
                "`origin.component`",
            ),
            ("x86_64 = \"amd64\"", "x86_64 = \"amd64/../x\"", "`assets.x86_64`"),
            (
                "apt = \"https://dl.google.com/linux/chrome/deb\"",
                "apt = \"ftp://example.org\"",
                "`origin.apt`",
            ),
            (
                "apt = \"https://dl.google.com/linux/chrome/deb\"",
                "apt = \"https://example.org\"\nlatest = \"latest\"",
                "not for an apt repository",
            ),
            (
                "icons = \"opt/google/chrome/product_logo_{size}.png\"",
                "icons = \"logo.png\"",
                "`{size}`",
            ),
            (
                "icons = \"opt/google/chrome/product_logo_{size}.png\"",
                "icons = \"../{size}.png\"",
                "`desktop.icons`",
            ),
            (
                "updates_itself = false",
                "updates_itself = true",
                "does not update itself",
            ),
        ] {
            assert!(GOOGLE_CHROME.contains(from), "{from}");
            let error = parse(&GOOGLE_CHROME.replace(from, to)).unwrap_err();
            assert!(error.contains(what), "{to}: {error}");
        }
        let github = CODEX.replace("format = \"tarball\"", "format = \"deb\"");
        assert!(parse(&github).unwrap_err().contains("apt repository"));
        let stray = CODEX.replace("[origin]\n", "[origin]\nsuite = \"stable\"\n");
        assert!(
            parse(&stray)
                .unwrap_err()
                .contains("`origin.suite` is for an apt repository")
        );
    }

    #[test]
    fn a_deb_s_recipe_names_no_install_step_only_a_deb_names_icons_and_musl_is_refused() {
        let step = format!("{GOOGLE_CHROME}\n[install]\nrun = [\"x\"]\ncreates = [\".local/bin/x\"]\n");
        let error = parse(&step).unwrap_err();
        assert!(error.contains("names no install step"), "{error}");
        let icons = T3_CODE.replace("[desktop]", "[desktop]\nicons = \"x_{size}.png\"");
        let error = parse(&icons).unwrap_err();
        assert!(error.contains("`desktop.icons` is for a `.deb`"), "{error}");
        let chrome = parse(GOOGLE_CHROME).unwrap();
        assert!(chrome.machine("x86_64", false).is_ok());
        assert!(chrome.machine("x86_64", true).unwrap_err().contains("glibc"));
    }

    #[test]
    fn the_shipped_claude_code_recipe_reads_and_is_supported() {
        let recipe = parse(CLAUDE_CODE).unwrap();
        recipe.check_supported().unwrap();
        assert_eq!(recipe.format, Format::Binary);
        assert!(recipe.updates_itself);
        assert_eq!(
            recipe.origin.url.as_deref(),
            Some("https://downloads.claude.ai/claude-code-releases")
        );
        assert_eq!(recipe.machine("x86_64", false).unwrap(), "x86_64");
        assert_eq!(recipe.machine("x86_64", true).unwrap(), "x86_64-musl");
        assert_eq!(recipe.machine("aarch64", true).unwrap(), "aarch64-musl");
        assert_eq!(
            recipe.asset_of("x86_64", "2.1.332").unwrap(),
            "2.1.332/linux-x64/claude.zst"
        );
        let Checksum::Manifest { file, field } = &recipe.checksum else {
            panic!("{:?}", recipe.checksum)
        };
        assert_eq!(file, "{version}/manifest.zst.json");
        assert_eq!(
            field.for_machine("x86_64-musl").unwrap(),
            "platforms.linux-x64-musl.checksum"
        );
        let step = recipe.install.as_ref().unwrap();
        assert_eq!(step.run, ["claude", "install", "{version}"]);
        assert!(step.makes_program("claude"));
        assert!(recipe.links.is_empty());
        assert!(recipe.signature.is_some());
    }

    #[test]
    fn a_machine_with_musl_takes_its_architecture_s_file_where_no_musl_one_is_named() {
        let recipe = parse(CODEX).unwrap();
        assert_eq!(recipe.machine("x86_64", true).unwrap(), "x86_64");
        assert!(recipe.machine("riscv64", false).unwrap_err().contains("riscv64"));
        let error = parse(&CODEX.replace("aarch64 =", "aarch64-glibc =")).unwrap_err();
        assert!(error.contains("`aarch64-glibc`"), "{error}");
    }

    #[test]
    fn a_vendor_s_site_needs_where_its_latest_version_is_and_paths_under_it() {
        for (change, what) in [
            (("latest = \"latest\"\n", ""), "`origin.latest`"),
            (("latest = \"latest\"", "latest = \"../latest\""), "`origin.latest`"),
            (("latest = \"latest\"", "latest = \"latest?x=1\""), "`origin.latest`"),
            (
                (
                    "url = \"https://downloads.claude.ai/claude-code-releases\"",
                    "url = \"ftp://example.org\"",
                ),
                "`origin.url`",
            ),
            (
                (
                    "x86_64 = \"{version}/linux-x64/claude.zst\"",
                    "x86_64 = \"/etc/passwd\"",
                ),
                "`assets.x86_64`",
            ),
            (
                ("file = \"{version}/manifest.zst.json\"", "file = \"../m.json\""),
                "`checksum.file`",
            ),
        ] {
            assert!(CLAUDE_CODE.contains(change.0), "{}", change.0);
            let error = parse(&CLAUDE_CODE.replace(change.0, change.1)).unwrap_err();
            assert!(error.contains(what), "{what}: {error}");
        }
        let pinned = CLAUDE_CODE.replace("latest = \"latest\"", "tag = \"2.1.332\"");
        parse(&pinned).unwrap();
        let both = CODEX.replace(
            "github = \"openai/codex\"",
            "github = \"openai/codex\"\nlatest = \"latest\"",
        );
        assert!(parse(&both).unwrap_err().contains("`origin.latest`"));
    }

    #[test]
    fn a_manifest_s_field_is_named_for_every_machine_or_for_all() {
        let missing = CLAUDE_CODE.replace("aarch64 = \"platforms.linux-arm64.checksum\"\n", "");
        let error = parse(&missing).unwrap_err();
        assert!(error.contains("no field for `aarch64`"), "{error}");
        let extra = CLAUDE_CODE.replace("aarch64 = \"{version}/linux-arm64/claude.zst\"\n", "");
        let error = parse(&extra).unwrap_err();
        assert!(error.contains("`checksum.field.aarch64`"), "{error}");
        let empty = CLAUDE_CODE.replace("platforms.linux-x64.checksum", "platforms..checksum");
        assert!(parse(&empty).unwrap_err().contains("`checksum.field.x86_64`"));
        let one = CODEX.replace(
            "source = \"github-digest\"",
            "source = \"manifest\"\nfile = \"manifest.json\"\nfield = \"sha256\"",
        );
        let recipe = parse(&one).unwrap();
        recipe.check_supported().unwrap();
        let Checksum::Manifest { field, .. } = &recipe.checksum else {
            panic!()
        };
        assert_eq!(field.for_machine("aarch64").unwrap(), "sha256");
        let old = CODEX.replace(
            "source = \"github-digest\"",
            "source = \"manifest\"\nurl = \"https://example.org/m.json\"\nfield = \"sha\"",
        );
        assert!(parse(&old).unwrap_err().contains("`url`"));
    }

    #[test]
    fn an_install_step_lists_what_it_makes_and_never_a_folder_other_apps_share() {
        let creates =
            "creates = [\".local/bin/claude\", \".local/share/claude\", \".local/state/claude\", \".cache/claude\"]";
        assert!(CLAUDE_CODE.contains(creates));
        for (bad, what) in [
            ("creates = []", "names nothing"),
            ("creates = [\".local/share\"]", "holds more than this app's files"),
            ("creates = [\".local/bin/\"]", "written plainly"),
            ("creates = [\".local//bin\"]", "written plainly"),
            ("creates = [\".local/./bin\"]", "written plainly"),
            ("creates = [\".local/.\"]", "written plainly"),
            ("creates = [\".cache/.\"]", "written plainly"),
            ("creates = [\".cache/claude/..\"]", "written plainly"),
            (
                "creates = [\".local/share/crowbaros/x\"]",
                "holds more than this app's files",
            ),
            ("creates = [\".cache\"]", "holds more than this app's files"),
            (
                "creates = [\".local/share/crowbaros/apps\"]",
                "holds more than this app's files",
            ),
            ("creates = [\"../elsewhere\"]", "`install.creates`"),
            ("creates = [\".ssh\"]", "must be under .local or .cache"),
            (
                "creates = [\".claude\", \".local/bin/claude\"]",
                "must be under .local or .cache",
            ),
            ("creates = [\".localx/bin\"]", "must be under .local or .cache"),
            ("creates = [\"/usr/bin/claude\"]", "`install.creates`"),
        ] {
            let error = parse(&CLAUDE_CODE.replace(creates, bad)).unwrap_err();
            assert!(error.contains(what), "{bad}: {error}");
        }
        let error =
            parse(&CLAUDE_CODE.replace("run = [\"claude\", \"install\", \"{version}\"]", "run = []")).unwrap_err();
        assert!(error.contains("`install.run`"), "{error}");
        let error = parse(&CLAUDE_CODE.replace("run = [\"claude\",", "run = [\"../claude\",")).unwrap_err();
        assert!(error.contains("`install.run`"), "{error}");
    }

    #[test]
    fn the_version_command_s_program_is_one_the_recipe_links_or_its_step_makes() {
        let recipe = parse(&CLAUDE_CODE.replace("creates = [\".local/bin/claude\", ", "creates = [")).unwrap();
        let error = recipe.check_supported().unwrap_err();
        assert!(error.contains("nor .local/bin/claude in `install.creates`"), "{error}");
        let recipe = parse(&format!("{CLAUDE_CODE}\n[links]\nclaude = \"claude\"\n")).unwrap();
        recipe.check_supported().unwrap();
        let bare = CLAUDE_CODE.split("# The version is given").next().unwrap();
        let error = parse(bare).unwrap().check_supported().unwrap_err();
        assert!(error.contains("or name an install step"), "{error}");
    }

    #[test]
    fn the_shipped_codex_recipe_reads_and_is_supported() {
        let recipe = parse(CODEX).unwrap();
        recipe.check_supported().unwrap();
        assert_eq!(recipe.origin.github.as_deref(), Some("openai/codex"));
        assert_eq!(recipe.checksum, Checksum::GithubDigest {});
        assert!(!recipe.updates_itself);
        assert_eq!(
            recipe.asset("x86_64").unwrap(),
            "codex-package-x86_64-unknown-linux-musl.tar.gz"
        );
        assert_eq!(
            recipe.asset("aarch64").unwrap(),
            "codex-package-aarch64-unknown-linux-musl.tar.gz"
        );
        assert_eq!(recipe.links_for("x86_64")["codex"], "bin/codex");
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
        let recipe = parse(&format!("{CODEX}\n[desktop]\nentry = \"x.desktop\"\n")).unwrap();
        let error = recipe.check_supported().unwrap_err();
        assert!(
            error.contains("`[desktop]`") && error.ends_with("is not supported yet"),
            "{error}"
        );
    }

    #[test]
    fn the_shipped_t3_code_recipe_reads_and_is_supported() {
        let recipe = parse(T3_CODE).unwrap();
        recipe.check_supported().unwrap();
        assert_eq!(recipe.format, Format::Appimage);
        assert_eq!(recipe.origin.github.as_deref(), Some("pingdotgg/t3code"));
        assert_eq!(recipe.checksum, Checksum::GithubDigest {});
        assert!(recipe.updates_itself);
        assert_eq!(recipe.asset("x86_64").unwrap(), "T3-Code-x86_64.AppImage");
        assert_eq!(recipe.asset("aarch64").unwrap(), "T3-Code-arm64.AppImage");
        assert_eq!(recipe.desktop.unwrap().entry.as_deref(), Some("t3code.desktop"));
        assert!(recipe.version.is_empty() && recipe.links.is_empty());
    }

    #[test]
    fn an_appimage_s_recipe_names_no_version_and_links_no_program() {
        let error = parse(&format!("version = [\"t3code\"]\n{T3_CODE}")).unwrap_err();
        assert!(error.contains("names no `version`"), "{error}");
        let recipe = parse(&format!("{T3_CODE}\n[links]\nt3code = \"t3-code.AppImage\"\n")).unwrap();
        assert!(recipe.check_supported().unwrap_err().contains("links no program"));
        let recipe = parse(&format!(
            "{T3_CODE}\n[install]\nrun = [\"t3code\"]\ncreates = [\".local/bin/t3code\"]\n"
        ))
        .unwrap();
        assert!(recipe.check_supported().unwrap_err().contains("names no install step"));
        for entry in ["../x.desktop", "x.txt", ""] {
            let text = T3_CODE.replace("entry = \"t3code.desktop\"", &format!("entry = {entry:?}"));
            assert!(parse(&text).unwrap_err().contains("`desktop.entry`"), "{entry}");
        }
        let error = parse(&T3_CODE.replace("[desktop]", "[desktop]\nicon = \"x\"")).unwrap_err();
        assert!(error.contains("`icon`"), "{error}");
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
            let text = CODEX.replace("codex = \"bin/codex\"", &format!("codex = {target:?}"));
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
        let dir = crate::vendor_apps::testdir::TestDir::new();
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

    #[test]
    fn root_steps_validate_expand_and_round_trip_through_toml() {
        let with_root = format!(
            "{CODEX}\n\
             [root]\n\
             packages = [\"libfoo\", \"bar\"]\n\n\
             [[root.install]]\n\
             argv = [\"/usr/bin/install\", \"-d\", \"/etc/codex-{{version}}\"]\n\
             cwd = \"/tmp\"\n\n\
             [[root.remove]]\n\
             argv = [\"/usr/bin/rm\", \"-rf\", \"/etc/codex-{{version}}\"]\n"
        );
        let recipe = parse(&with_root).unwrap();
        recipe.check_supported().unwrap();
        assert!(recipe.needs_root());
        let acts = recipe.install_root_acts("1.2.3").unwrap();
        assert_eq!(acts.len(), 2);
        assert_eq!(
            acts[0],
            RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": ["libfoo", "bar"] }),
            }
        );
        assert_eq!(
            acts[1],
            RootAct::Command {
                argv: vec!["/usr/bin/install".into(), "-d".into(), "/etc/codex-1.2.3".into()],
                cwd: "/tmp".into(),
            }
        );
        let remove = recipe.remove_root_commands("1.2.3").unwrap();
        assert_eq!(remove.len(), 1);
        assert_eq!(remove[0].argv, vec!["/usr/bin/rm", "-rf", "/etc/codex-1.2.3"]);
        assert_eq!(remove[0].cwd, "/");

        // Hostile upstream tags are refused before root expansion.
        for bad_tag in ["", "../etc", "-rf", ".hidden", "1.0/../../etc", "1.0;id"] {
            assert!(recipe.install_root_acts(bad_tag).is_err(), "tag {bad_tag:?} must fail");
            assert!(
                recipe.remove_root_commands(bad_tag).is_err(),
                "tag {bad_tag:?} must fail"
            );
        }

        // Canonical TOML round-trips cleanly for all shipped recipes and a [root] recipe.
        for sample in [CODEX, CLAUDE_CODE, T3_CODE, GOOGLE_CHROME, with_root.as_str()] {
            let parsed = parse(sample).unwrap();
            let rendered = parsed.to_toml();
            let reparsed =
                parse(&rendered).unwrap_or_else(|e| panic!("failed to reparse rendered TOML:\n{rendered}\nerror: {e}"));
            assert_eq!(parsed, reparsed);
        }

        // Invalid [root] sections are refused cleanly.
        for (bad_root, needle) in [
            ("[root]\n", "names no packages"),
            ("[root]\npackages = [\"-y\"]\n", "valid Void package"),
            ("[[root.install]]\nargv = []\n", "must name a program"),
            (
                "[[root.install]]\nargv = [\"./rel\"]\n",
                "absolute path or a plain program",
            ),
            (
                "[[root.install]]\nargv = [\"/usr/bin/{version}\"]\n",
                "must not substitute",
            ),
            (
                "[[root.install]]\nargv = [\"/usr/bin/true\"]\ncwd = \"relative\"\n",
                "absolute path",
            ),
        ] {
            let err = parse(&format!("{CODEX}\n{bad_root}")).unwrap_err();
            assert!(err.contains(needle), "{bad_root} -> {err}");
        }
    }

    #[test]
    fn list_all_merges_person_over_shipped_and_collects_warnings() {
        let dir = crate::vendor_apps::testdir::TestDir::new();
        let (person, shipped) = (dir.path().join("person"), dir.path().join("shipped"));
        std::fs::create_dir_all(&person).unwrap();
        std::fs::create_dir_all(&shipped).unwrap();
        std::fs::write(shipped.join("codex.toml"), CODEX).unwrap();
        std::fs::write(shipped.join("t3-code.toml"), T3_CODE).unwrap();
        std::fs::write(person.join("codex.toml"), CODEX.replace("OpenAI's", "My")).unwrap();
        std::fs::write(person.join("broken.toml"), "not valid = [").unwrap();
        let places = Places { person, shipped };
        let (found, warnings) = places.list_all();
        let names: Vec<&str> = found.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["codex", "t3-code"]);
        assert!(found[0].mine && found[0].replaces.is_some());
        assert!(!found[1].mine && found[1].replaces.is_none());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("broken.toml"));
    }
}
