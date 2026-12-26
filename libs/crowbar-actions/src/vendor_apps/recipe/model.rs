use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::apps::PERSONAL_BIN;

use crowbar_ipc::root_helper::{MAX_COMMAND_ARG_BYTES, MAX_COMMAND_ARGS, RootAct, misleads};
use serde::{Deserialize, Serialize};

/// Where GitHub's own API answers.
pub const GITHUB_API: &str = "https://api.github.com";
pub(super) const GITHUB_SITE: &str = "https://github.com/";

/// The architectures a recipe may name a file for, as Rust names them.
pub(super) const ARCHITECTURES: &[&str] = &["x86_64", "aarch64"];
/// What a machine's key in `assets` ends with when its file is for musl's
/// libc: `x86_64-musl`. A machine with musl takes that file where a recipe
/// names one, and its architecture's otherwise.
pub(super) const MUSL: &str = "-musl";

pub(super) const ASKS_FOR_A_VERSION: [&str; 5] = ["--version", "-V", "-v", "-version", "version"];

pub(super) const MISLEADS: &str = "holds a control character, or one that is drawn as nothing or as another space";

/// Maximum bytes in a release tag substituted into `[root]` command arguments.
const MAX_ROOT_VERSION_BYTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub format: Format,
    /// Whether the app keeps itself up to date, so `vendor-apps update` leaves it.
    pub updates_itself: bool,
    /// The command that prints the app's version. Its first word is one of
    /// the programs in `links`. An AppImage names none: its version is read
    /// from its launcher entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub version: Vec<String>,
    /// Environment variables set for `version`, for an app that would
    /// otherwise answer for something else, such as a server it finds.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub version_env: BTreeMap<String, String>,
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
    /// The program of Base's that starts the app, in place of the app's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Start>,
    /// What removing the app runs first, and what the app keeps of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove: Option<Removal>,
    /// Privileged system acts run through Base's root helper behind one Fulcrum
    /// ask. When omitted, the recipe runs solely as the person with
    /// no root and no ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<RootSteps>,
    /// The app's files that root puts in a folder of its own. Only a recipe
    /// CrowbarOS ships may have this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<System>,
    /// The place for the signature a release carries. It is read, and no
    /// signature is checked yet: each install says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<toml::Table>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// A tar archive compressed with gzip, or with zstd where its name ends
    /// in `.zst`, unpacked into the app's folder.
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
    /// The format as a recipe's `format` key spells it.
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
    /// The packages to take from the apt repository, in place of `package`,
    /// for an app with `[system]` that comes in several.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<String>,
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
    /// The other hosts the origin may redirect to, each as `host` or
    /// `host:port`. A redirect to any other host is refused, but for
    /// GitHub's own hosts with `github`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirects: Vec<String>,
}

impl Origin {
    /// Each package to take from the apt repository.
    pub fn every_package(&self) -> Vec<&str> {
        self.package.iter().chain(&self.packages).map(String::as_str).collect()
    }

    /// Whether GitHub itself is asked for the releases, and not another API
    /// that answers as it does.
    pub fn is_github_s_own(&self) -> bool {
        let api = self.api.as_deref().unwrap_or(GITHUB_API);
        self.github.is_some() && api.trim_end_matches('/') == GITHUB_API
    }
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
    /// The value for this machine, or the one value all machines share.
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
    /// `.deb`, one in its `usr/share/applications`, or a path in the app's
    /// folder. Needed only where there is more than one, or none there. For
    /// a tarball, a path in the app's folder, and always needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// For a tarball, or a `.deb` that keeps its icons outside the hicolor
    /// theme, where each size is in the app's folder: a path in which
    /// `{size}` stands for the edge, such as
    /// `opt/google/chrome/product_logo_{size}.png`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icons: Option<String>,
    /// Display name for a terminal launcher supplied by the recipe for a DwarFS AppImage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// Wayland application ID of the app's windows, for matching them to a
    /// launcher entry whose own `StartupWMClass` does not name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    /// Square PNG beside an AppImage recipe to use as its launcher icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_file: Option<String>,
}

/// A program Base ships in `/usr/local/lib/crowbaros/start/` that starts the
/// app. The app's link and launcher entry run it with the app's own program
/// as its first argument, or the app's own program where Base has none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    /// Its name in that folder.
    pub with: String,
    /// Actions it adds to the app's launcher entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<StartAction>,
}

/// One action a [`Start`] program adds to the launcher entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartAction {
    /// Its ID in the entry: lowercase letters, digits and `-`.
    pub id: String,
    /// What the launcher calls it.
    pub name: String,
    /// The one argument the action starts the program with.
    pub argument: String,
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

/// What removing the app does besides deleting what was installed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removal {
    /// A command run as the person before the app's files are removed, and
    /// after any `[root]` removal acts, such as one that stops the app's own
    /// background server. Its first word is a
    /// program the app links, or one its install step makes in
    /// `~/.local/bin`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<String>,
    /// What the app keeps of its own, as paths from the person's home.
    /// Removing the app leaves each, and says how large it is and how to
    /// delete it. None is, holds or is in a path `work` names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keeps: Vec<String>,
    /// Where the person's own work can be beside what the app keeps, such
    /// as its git worktrees, as paths from the home. Removing the app leaves
    /// each, and never offers to delete it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work: Vec<String>,
    /// One line that says what is in the paths `keeps` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds: Option<String>,
}

fn default_root_cwd() -> String {
    "/".to_string()
}

/// One explicit root command (`argv` and working directory, never a shell
/// string) executed by Base's root helper behind Fulcrum's ask.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootCommand {
    pub argv: Vec<String>,
    #[serde(default = "default_root_cwd")]
    pub cwd: String,
}

/// Validates an upstream release tag before substituting `{version}` into any
/// `[root]` command argument.
pub(super) fn check_root_version_tag(tag: &str) -> Result<(), String> {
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

/// Validates one explicit root command (`argv` and `cwd`).
pub(super) fn check_root_command(cmd: &RootCommand) -> Result<(), String> {
    let Some(program) = cmd.argv.first() else {
        return Err("`argv` must name a program".into());
    };
    if cmd.argv.len() > MAX_COMMAND_ARGS {
        return Err(format!("`argv` has more than {MAX_COMMAND_ARGS} arguments"));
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
        if arg.len() > MAX_COMMAND_ARG_BYTES {
            return Err(format!("an argument exceeds {MAX_COMMAND_ARG_BYTES} bytes"));
        }
        if arg.contains('\0') {
            return Err("`argv` must not contain NUL bytes".into());
        }
    }
    if !cmd.cwd.starts_with('/') || cmd.cwd.len() > MAX_COMMAND_ARG_BYTES || cmd.cwd.contains('\0') {
        return Err(format!("`cwd` ({:?}) must be an absolute path", cmd.cwd));
    }
    if let Some(text) = cmd
        .argv
        .iter()
        .chain([&cmd.cwd])
        .find(|text| text.chars().any(misleads))
    {
        return Err(format!("{text:?} {MISLEADS}"));
    }
    Ok(())
}

impl RootCommand {
    /// Whether any argument contains `{version}`.
    pub(super) fn uses_version(&self) -> bool {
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
    pub(super) fn expanded(&self, version: &str) -> Result<Self, String> {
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
    /// Void XBPS packages the app needs, each installed via `software install`
    /// before the vendor app where XBPS does not have it already.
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
    /// Leaves out each Void package `is_installed` already has.
    pub(super) fn install_acts(
        &self,
        version: &str,
        is_installed: impl Fn(&str) -> bool,
    ) -> Result<Vec<RootAct>, String> {
        let missing: Vec<String> = self.packages.iter().filter(|p| !is_installed(p)).cloned().collect();
        let mut acts = Vec::with_capacity(usize::from(!missing.is_empty()) + self.install.len());
        if !missing.is_empty() {
            acts.push(RootAct::software_install(&missing, Some(true)));
        }
        for cmd in &self.install {
            acts.push(cmd.to_root_act(Some(version))?);
        }
        Ok(acts)
    }

    /// Expanded remove commands recorded at install time so removal works even
    /// if the recipe changes later, validating `{version}` expansion and every
    /// resulting command.
    pub(super) fn expanded_remove(&self, version: &str) -> Result<Vec<RootCommand>, String> {
        self.remove.iter().map(|cmd| cmd.expanded(version)).collect()
    }
}

/// The files of an app that go in a folder of root's under `/opt`, in place of
/// the app's folder in the home. They are the files of the one release that
/// CrowbarOS lists for the app
/// ([`crowbar_ipc::root_helper::SystemFilesRule`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct System {
    /// The list CrowbarOS ships, by name: the recipe's own.
    pub files: String,
    /// The folder in the packages whose files go there.
    pub from: String,
    /// What is left out of that folder, each a path in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leave: Vec<String>,
    /// Files from elsewhere in the packages that go there too: the path each
    /// gets there, and the one it has in the packages.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub also: BTreeMap<String, String>,
}

impl Recipe {
    /// The Void packages the app needs. An update never removes one of them.
    pub fn void_packages(&self) -> &[String] {
        self.root.as_ref().map_or(&[], |root| &root.packages)
    }

    pub(super) fn asks_plainly_for_its_version(&self) -> bool {
        matches!(&self.version[..], [] | [_, _])
            && self
                .version
                .iter()
                .skip(1)
                .all(|word| ASKS_FOR_A_VERSION.contains(&word.as_str()))
    }

    /// The commands that installing the app adds to the person's own: each
    /// program it links, and each that its install step makes among them.
    pub fn commands_added(&self) -> BTreeSet<&str> {
        let made = self.install.iter().flat_map(|step| &step.creates);
        let made = made.filter_map(|path| Path::new(path).strip_prefix(PERSONAL_BIN).ok()?.to_str());
        self.links.keys().map(String::as_str).chain(made).collect()
    }

    /// The commands of the recipe that run as the person, each with the variables
    /// it gets: its vendor's own install step, the one before a removal, and
    /// the one that asks for the version where that says or gets more than
    /// it needs.
    pub fn commands(&self) -> Vec<(&BTreeMap<String, String>, &[String])> {
        const NOTHING: &BTreeMap<String, String> = &BTreeMap::new();
        let is_plain = self.version_env.is_empty() && self.asks_plainly_for_its_version();
        let version = (!is_plain).then_some((&self.version_env, &self.version[..]));
        let install = self.install.as_ref().map(|step| (NOTHING, &step.run[..]));
        let removal = self.remove.as_ref().map(|removal| (NOTHING, &removal.before[..]));
        let named = [version, install, removal].into_iter().flatten();
        named.filter(|(_, words)| !words.is_empty()).collect()
    }

    /// Whether installing the app gives it a launcher entry.
    pub fn has_launcher_entry(&self) -> bool {
        self.format == Format::Appimage || self.desktop.is_some()
    }

    /// Whether this recipe declares any privileged acts for the root helper.
    pub fn needs_root(&self) -> bool {
        self.root.is_some() || self.system.is_some()
    }

    /// Ordered list of root acts to run behind one ask during install or
    /// update. A Void package `is_installed` already has is left out, and
    /// every command is kept: nothing tells whether one is met.
    pub fn install_root_acts(
        &self,
        version: &str,
        is_installed: impl Fn(&str) -> bool,
    ) -> Result<Vec<RootAct>, String> {
        match &self.root {
            Some(r) => r.install_acts(version, is_installed),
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
            match self.origin.api.as_deref() {
                Some(api) if !self.origin.is_github_s_own() => {
                    format!("{}/repos/{repo}", api.trim_end_matches('/'))
                }
                _ => format!("github:{repo}"),
            }
        } else if let Some(url) = &self.origin.url {
            url.clone()
        } else if let Some(folder) = &self.origin.manifests {
            folder.clone()
        } else if let Some(apt) = &self.origin.apt {
            match self.origin.every_package().join(", ") {
                packages if packages.is_empty() => apt.clone(),
                packages => format!("{apt} ({packages})"),
            }
        } else {
            String::new()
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
        Ok(with_either_version(self.asset(machine)?, version))
    }

    /// Each link's name and the file it points at, for this architecture.
    pub fn links_for(&self, arch: &str) -> BTreeMap<String, String> {
        self.links
            .iter()
            .map(|(name, target)| (name.clone(), target.replace("{arch}", arch)))
            .collect()
    }
}

/// Whether what an install step creates holds `~/.local/bin/<program>`.
pub fn makes_program(creates: &[String], program: &str) -> bool {
    creates.iter().any(|path| *path == format!(".local/bin/{program}"))
}

impl InstallStep {
    /// Whether the step makes `~/.local/bin/<program>`.
    pub fn makes_program(&self, program: &str) -> bool {
        makes_program(&self.creates, program)
    }
}

pub(super) fn with_either_version(text: &str, version: &str) -> String {
    let text = text.replace("{version-no-v}", version.strip_prefix('v').unwrap_or(version));
    with_version(&text, version)
}

/// `{version}` in a recipe's text stands for the release's version.
pub fn with_version(text: &str, version: &str) -> String {
    text.replace("{version}", version)
}
