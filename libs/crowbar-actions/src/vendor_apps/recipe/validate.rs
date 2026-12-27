use std::collections::BTreeMap;
use std::path::Path;

use crowbar_ipc::root_helper::{
    MAX_ACTS_BESIDE_SYSTEM_FILES, MAX_BATCH_ACTS, MAX_PACKAGES_PER_ACT, is_valid_app_name, is_valid_xbps_package_name,
    misleads,
};
use url::Url;

use super::app::check_line;
use super::model::{
    ARCHITECTURES, Checksum, Field, Format, MISLEADS, MUSL, Origin, Recipe, Removal, RootSteps, Start, System,
    check_root_command, with_either_version, with_version,
};

pub(crate) const MAX_HOLDS: usize = 180;

/// Folders of the home that hold more than one app's files, which no
/// install step may claim as its own.
const SHARED: &[&str] = &[
    ".cache",
    ".config",
    ".local",
    crate::apps::PERSONAL_BIN,
    ".local/lib",
    ".local/share",
    crate::apps::PERSONAL_APPLICATIONS,
    crate::apps::PERSONAL_ICONS,
    ".local/state",
];

/// The most variables `version_env` may set.
pub const MAX_VERSION_ENV: usize = 16;
const MAX_VARIABLE_NAME_BYTES: usize = 64;
const MAX_VARIABLE_VALUE_BYTES: usize = 1024;
const MAX_APP_ID_BYTES: usize = 255;

/// An app's name: what its recipe file, its folder, and its record are called.
pub fn check_name(name: &str) -> Result<(), String> {
    if is_valid_app_name(name) {
        Ok(())
    } else {
        Err(format!(
            "{name:?} is not an app's name: use lowercase letters, digits, `.`, `_`, and `-`, starting with a letter or digit"
        ))
    }
}

impl Recipe {
    /// What any recipe must hold, whether or not this version can install it.
    pub(super) fn check_shape(&self) -> Result<(), String> {
        match (self.format, self.version.is_empty()) {
            (Format::Appimage, false) => {
                return Err(
                    "an AppImage's version is read from its launcher entry, so its recipe names no `version`".into(),
                );
            }
            (Format::Appimage, true) | (_, false) => {}
            (_, true) => return Err("`version` names no command".into()),
        }
        if self.version.is_empty() && !self.version_env.is_empty() {
            return Err("`version_env` is for the command `version` names, and this recipe names none".into());
        }
        check_version_env(&self.version_env)?;
        let origin = &self.origin;
        let apt_keys = [
            ("suite", &origin.suite),
            ("component", &origin.component),
            ("package", &origin.package),
        ];
        let packages = (!origin.packages.is_empty()).then_some("packages");
        let keys = apt_keys
            .iter()
            .filter(|(_, value)| value.is_some())
            .map(|(key, _)| *key);
        if origin.apt.is_none()
            && let Some(key) = keys.chain(packages).next()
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
                check_site("origin.manifests", folder)?;
                if origin.api.is_some() || origin.latest.is_some() {
                    return Err("`origin.api` and `origin.latest` are not for release manifests".into());
                }
                if origin.tag.is_some() {
                    return Err("`origin.tag` is not for release manifests, which name only the latest release".into());
                }
            }
            (None, None, Some(apt)) => {
                check_site("origin.apt", apt)?;
                if let Some(key) = packages {
                    if self.system.is_none() {
                        return Err("`origin.packages` is for a recipe with `[system]`".into());
                    }
                    check_packages(origin).map_err(|e| format!("`origin.{key}`: {e}"))?;
                }
                for (key, value) in apt_keys {
                    if key == "package" && packages.is_some() {
                        continue;
                    }
                    let value = value
                        .as_deref()
                        .ok_or_else(|| format!("`origin.apt` needs `origin.{key}`"))?;
                    check_apt_word(value).map_err(|e| format!("`origin.{key}`: {e}"))?;
                }
                if origin.api.is_some() || origin.latest.is_some() {
                    return Err("`origin.api` and `origin.latest` are not for an apt repository".into());
                }
            }
            (Some(repository), None, None) => {
                check_repository(repository)?;
                if let Some(api) = origin.api.as_ref().filter(|_| !origin.is_github_s_own()) {
                    check_site("origin.api", api)?;
                }
            }
            (None, Some(url), None) => {
                check_site("origin.url", url)?;
                if origin.api.is_some() {
                    return Err("`origin.api` is for GitHub, not a vendor's site".into());
                }
                match &origin.latest {
                    Some(latest) => check_site_path(latest, latest).map_err(|e| format!("`origin.latest`: {e}"))?,
                    None if origin.tag.is_none() => {
                        return Err("`origin.url` needs `origin.latest`, the file that names the latest version, or `origin.tag`".into());
                    }
                    None => {}
                }
            }
            _ => return Err("`origin` must name one of `github`, `url`, `apt`, and `manifests`".into()),
        }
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
        for host in &origin.redirects {
            check_host(host).map_err(|e| format!("`origin.redirects`: {e}"))?;
        }
        let unpacked = matches!(self.format, Format::Deb | Format::Tarball);
        if self.desktop.as_ref().is_some_and(|d| d.icons.is_some()) && !unpacked {
            return Err(
                "`desktop.icons` is for a `.deb` or a tarball, whose icons are files in the app's folder".into(),
            );
        }
        if origin.github.is_some() && origin.latest.is_some() {
            return Err("`origin.latest` is for a vendor's site (`origin.url`)".into());
        }
        // Validate asset values per origin: apt arch, URL/manifest relative path, or GitHub filename.
        let check_file = |file: &str, with_version: fn(&str, &str) -> String| match (&origin.url, apt) {
            (_, true) => check_apt_word(file),
            (Some(_), false) => check_site_path(file, &with_version(file, "1")),
            (None, false) if manifests => check_site_path(file, file),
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
            check_file(file, with_either_version).map_err(|e| format!("`assets.{machine}`: {e}"))?;
        }
        match &self.checksum {
            Checksum::GithubDigest {} | Checksum::Apt {} | Checksum::Manifests {} => {}
            Checksum::Sums { file } => check_file(file, with_version).map_err(|e| format!("`checksum.file`: {e}"))?,
            Checksum::Manifest { file, field } => {
                check_file(file, with_version).map_err(|e| format!("`checksum.file`: {e}"))?;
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
        if let Some(desktop) = &self.desktop
            && let Some(name) = &desktop.terminal
        {
            if self.format != Format::Appimage || self.updates_itself || desktop.entry.is_some() {
                return Err("`desktop.terminal` requires an AppImage without self-updates or `desktop.entry`".into());
            }
            if name.trim().is_empty() || name.chars().any(|c| c.is_control() || c == '\\') {
                return Err("`desktop.terminal` must be a single display name".into());
            }
        }
        if let Some(desktop) = &self.desktop
            && let Some(id) = &desktop.app_id
            && (id.is_empty()
                || id.len() > MAX_APP_ID_BYTES
                || !id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)))
        {
            return Err(format!(
                "`desktop.app_id` must be made of letters, digits, dots, underscores or hyphens, at most {MAX_APP_ID_BYTES}"
            ));
        }
        if let Some(file) = self.desktop.as_ref().and_then(|d| d.icon_file.as_deref()) {
            check_file_name(file).map_err(|e| format!("`desktop.icon_file`: {e}"))?;
            if self.format != Format::Appimage || !file.ends_with(".png") {
                return Err("`desktop.icon_file` must name a PNG beside an AppImage recipe".into());
            }
        }
        if let Some(entry) = self.desktop.as_ref().and_then(|d| d.entry.as_deref()) {
            let checked = if unpacked {
                check_relative(entry)
            } else {
                check_file_name(entry)
            };
            checked.map_err(|e| format!("`desktop.entry`: {e}"))?;
            if !entry.ends_with(".desktop") {
                return Err(format!("`desktop.entry`: {entry:?} is not a launcher entry's name"));
            }
        }
        if self.format == Format::Tarball && self.desktop.as_ref().is_some_and(|d| d.entry.is_none()) {
            return Err(
                "a tarball's `[desktop]` needs `desktop.entry`, its launcher entry's path in the app's folder".into(),
            );
        }
        if let Some(icons) = self.desktop.as_ref().and_then(|d| d.icons.as_deref()) {
            check_relative(icons).map_err(|e| format!("`desktop.icons`: {e}"))?;
            if !icons.contains("{size}") {
                return Err(format!(
                    "`desktop.icons`: {icons:?} has no `{{size}}` for the icon's edge"
                ));
            }
        }
        if let Some(start) = &self.start {
            if !matches!(self.format, Format::Deb | Format::Appimage) || !self.has_launcher_entry() {
                return Err("`[start]` is for a `.deb` with a launcher entry (`[desktop]`) or an AppImage".into());
            }
            check_start(start)?;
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
        for (key, words) in [
            ("version", Some(&self.version)),
            ("install.run", self.install.as_ref().map(|step| &step.run)),
            ("install.creates", self.install.as_ref().map(|step| &step.creates)),
            ("remove.before", self.remove.as_ref().map(|removal| &removal.before)),
        ] {
            if let Some(word) = words.and_then(|words| words.iter().find(|word| word.chars().any(misleads))) {
                return Err(format!("`{key}`: {word:?} {MISLEADS}"));
            }
        }
        if let Some(removal) = &self.remove {
            let creates = self.install.as_ref().map_or(&[][..], |step| &step.creates[..]);
            removal.check(creates)?;
        }
        if let Some(root) = &self.root {
            check_root_steps(root)?;
        }
        if let Some(system) = &self.system {
            self.check_system(system)?;
        }
        Ok(())
    }

    fn check_system(&self, system: &System) -> Result<(), String> {
        if self.format != Format::Deb {
            return Err("`[system]` is for a `.deb`".into());
        }
        if self.origin.tag.is_some() {
            return Err("`origin.tag` is not for a recipe with `[system]`: CrowbarOS lists the one release".into());
        }
        if self.start.is_some() || self.remove.as_ref().is_some_and(|removal| !removal.before.is_empty()) {
            return Err("a recipe with `[system]` names neither `[start]` nor `remove.before`".into());
        }
        if let Some(root) = &self.root {
            let acts = usize::from(!root.packages.is_empty()) + root.install.len().max(root.remove.len());
            if acts > MAX_ACTS_BESIDE_SYSTEM_FILES {
                return Err(format!(
                    "`root` has {acts} acts, more than the {MAX_ACTS_BESIDE_SYSTEM_FILES} one ask shows beside `[system]`"
                ));
            }
        }
        check_name(&system.files).map_err(|e| format!("`system.files`: {e}"))?;
        check_relative(&system.from).map_err(|e| format!("`system.from`: {e}"))?;
        for path in &system.leave {
            check_relative(path).map_err(|e| format!("`system.leave`: {e}"))?;
        }
        for (to, from) in &system.also {
            for path in [to, from] {
                check_relative(path).map_err(|e| format!("`system.also`: {e}"))?;
            }
        }
        Ok(())
    }

    /// Refuses what this version of the command cannot do yet. Each part
    /// left is named, so the person knows the recipe is not at fault.
    pub fn check_supported(&self) -> Result<(), String> {
        let not_yet = |what: String| Err(format!("{what} is not supported yet"));
        if let Some(program) = self.remove.as_ref().and_then(|removal| removal.before.first()) {
            let made = self.install.as_ref().is_some_and(|step| step.makes_program(program));
            if !self.links.contains_key(program) && !made {
                return Err(format!(
                    "`remove.before` starts with `{program}`, which is neither one of the programs in `links` nor .local/bin/{program} in `install.creates`"
                ));
            }
        }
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
        if self.desktop.is_some() && self.format == Format::Binary {
            return not_yet("a launcher entry and icons for a bare binary (`[desktop]`)".into());
        }
        let program = &self.version[0];
        if self.desktop.is_some() && !self.links.contains_key(program) {
            return Err(format!(
                "`version` starts with `{program}`, which the launcher entry starts, and which is not one of the programs in `links`"
            ));
        }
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
}

impl Removal {
    pub(super) fn check(&self, creates: &[String]) -> Result<(), String> {
        if self.before.is_empty() && self.keeps.is_empty() && self.work.is_empty() {
            return Err("`[remove]` names none of `before`, `keeps` and `work`".into());
        }
        if let Some(holds) = &self.holds {
            if self.keeps.is_empty() {
                return Err("`remove.holds` says what is in the paths `remove.keeps` names, and it names none".into());
            }
            check_line("remove.holds", holds, MAX_HOLDS)?;
        }
        if let Some(program) = self.before.first() {
            check_name(program).map_err(|e| format!("`remove.before`: {e}"))?;
        }
        let within = |inner: &str, outer: &str| inner == outer || inner.starts_with(&format!("{outer}/"));
        let overlaps = |path: &str, others: &[String]| {
            let other = others.iter().find(|other| within(path, other) || within(other, path));
            other.cloned()
        };
        for path in &self.work {
            check_work(path)?;
        }
        for path in &self.keeps {
            check_keeps(path)?;
            if let Some(work) = overlaps(path, &self.work) {
                return Err(format!(
                    "`remove.keeps` names {path}, which overlaps {work} in `remove.work`, where the person's own work can be: name only what the app keeps beside it"
                ));
            }
        }
        for (key, paths) in [("keeps", &self.keeps), ("work", &self.work)] {
            for path in paths {
                if let Some(made) = overlaps(path, creates) {
                    return Err(format!(
                        "`remove.{key}` names {path}, which overlaps {made} in `install.creates`, which removing the app deletes"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The environment variables of a recipe's `version_env`, or of the copy an
/// install's record keeps.
pub fn check_version_env(variables: &BTreeMap<String, String>) -> Result<(), String> {
    if variables.len() > MAX_VERSION_ENV {
        return Err(format!("`version_env` names more than {MAX_VERSION_ENV} variables"));
    }
    variables
        .iter()
        .try_for_each(|(name, value)| check_variable(name, value))
}

fn check_variable(name: &str, value: &str) -> Result<(), String> {
    if name.len() > MAX_VARIABLE_NAME_BYTES || value.len() > MAX_VARIABLE_VALUE_BYTES {
        return Err(format!(
            "`version_env` names a variable longer than {MAX_VARIABLE_NAME_BYTES} bytes, or gives one a value longer than {MAX_VARIABLE_VALUE_BYTES}"
        ));
    }
    let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !named {
        return Err(format!(
            "`version_env` names {name:?}, which is not an environment variable: use letters, digits and `_`, not starting with a digit"
        ));
    }
    if value.chars().any(misleads) {
        return Err(format!("`version_env.{name}` {MISLEADS}"));
    }
    Ok(())
}

/// Validates a `[start]` section: its words go into a script and a launcher
/// entry, so they hold nothing either reads as more than a word.
fn check_start(start: &Start) -> Result<(), String> {
    check_name(&start.with).map_err(|e| format!("`start.with`: {e}"))?;
    let word = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    for (i, action) in start.actions.iter().enumerate() {
        if !word(&action.id) || start.actions[..i].iter().any(|other| other.id == action.id) {
            return Err(format!(
                "`start.actions` names {:?}: an action's ID is its own, made of lowercase letters, digits and `-`",
                action.id
            ));
        }
        if action.name.trim().is_empty() || action.name.chars().any(|c| c.is_control() || c == '\\') {
            return Err(format!(
                "`start.actions.{}`: `name` must be a single display name",
                action.id
            ));
        }
        let option = action.argument.strip_prefix("--");
        if !option.is_some_and(|rest| word(rest) && !rest.starts_with('-')) {
            return Err(format!(
                "`start.actions.{}`: `argument` must be one option, such as `--sign-in`",
                action.id
            ));
        }
    }
    Ok(())
}

/// Validates a `[root]` section against the root helper's bounds and rules.
fn check_root_steps(root: &RootSteps) -> Result<(), String> {
    if root.packages.is_empty() && root.install.is_empty() && root.remove.is_empty() {
        return Err("`[root]` names no packages or root commands".into());
    }
    if root.packages.len() > MAX_PACKAGES_PER_ACT {
        return Err(format!(
            "`root.packages` names more than {MAX_PACKAGES_PER_ACT} Void packages"
        ));
    }
    for pkg in &root.packages {
        if !is_valid_xbps_package_name(pkg) {
            return Err(format!("`root.packages`: {pkg:?} is not a valid Void package name"));
        }
    }
    let install_count = usize::from(!root.packages.is_empty()) + root.install.len();
    if install_count > MAX_BATCH_ACTS {
        return Err(format!(
            "`root` has {install_count} install acts, more than the root helper's limit of {MAX_BATCH_ACTS}"
        ));
    }
    let remove_count = usize::from(!root.packages.is_empty()) + root.remove.len();
    if remove_count > MAX_BATCH_ACTS {
        return Err(format!(
            "`root` has {remove_count} removal acts, more than the root helper's limit of {MAX_BATCH_ACTS}"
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

/// A path an install step makes, from the home, as `install.creates` and
/// an install's record name it. It is written one way only, so it is
/// compared, and removed, as it is written: parts joined by single `/`,
/// none `.` or `..`, and no `/` at either end. It is under `.local` or
/// `.cache`, and is not a folder other apps share.
pub fn check_creates(path: &str) -> Result<(), String> {
    check_own_path("install.creates", path)?;
    if !path.starts_with(".local/") && !path.starts_with(".cache/") {
        return Err(format!(
            "`install.creates` names {path}: a step's files must be under .local or .cache, \
             where the home keeps programs, their data, their state, and their caches"
        ));
    }
    Ok(())
}

/// What a home holds of the person's own, which no app keeps as its own.
const PERSONS_OWN: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".pki",
    ".password-store",
    ".local/share/keyrings",
    ".bashrc",
    ".bash_profile",
    ".bash_logout",
    ".profile",
    ".zshrc",
    ".zprofile",
    ".inputrc",
    ".gitconfig",
    ".git-credentials",
    ".netrc",
    ".npmrc",
    ".aws",
    ".kube",
    ".docker",
    ".config/gh",
    ".local/share/password-store",
];

/// A path an app keeps of its own, from the home, as `remove.keeps` and an
/// install's record name it: written as `install.creates` is, a dot folder
/// or file of the home or a path under one, and not a folder other apps
/// share.
pub fn check_keeps(path: &str) -> Result<(), String> {
    check_own_path("remove.keeps", path)?;
    let under = |folder: &str| path == folder || path.starts_with(&format!("{folder}/"));
    if PERSONS_OWN.iter().any(|folder| under(folder)) {
        return Err(format!(
            "`remove.keeps` names {path}, which holds the person's own keys or settings, not an app's"
        ));
    }
    check_dot_path("remove.keeps", path)
}

/// A path where the person's own work can be beside what an app keeps, from
/// the home, as `remove.work` and an install's record name it: written as
/// `remove.keeps` is.
pub fn check_work(path: &str) -> Result<(), String> {
    check_own_path("remove.work", path)?;
    check_dot_path("remove.work", path)
}

fn check_dot_path(key: &str, path: &str) -> Result<(), String> {
    if path.starts_with('.') {
        Ok(())
    } else {
        Err(format!(
            "`{key}` names {path}: it is a dot folder or file of the home, or a path under one"
        ))
    }
}

fn check_own_path(key: &str, path: &str) -> Result<(), String> {
    let plain = !path.is_empty()
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    if !plain {
        return Err(format!(
            "`{key}` names {path:?}: a path from the home is written plainly, its parts joined \
             by single `/`, with no `.` or `..` part and no `/` at either end"
        ));
    }
    let under = |folder: &str| path == folder || path.starts_with(&format!("{folder}/"));
    let is_shared = SHARED.contains(&path) || under(".local/share/Trash") || under(".local/share/crowbaros");
    if is_shared || under(crowbar_fs::PERSON_CONFIG_DIR) {
        return Err(format!("`{key}` names {path}, which holds more than this app's files"));
    }
    Ok(())
}

const GITHUB_HOSTS: [&str; 2] = ["github.com", "githubusercontent.com"];
const LONGEST_ADDRESS: usize = 300;

fn is_asked_as_written(address: &str) -> bool {
    let plain = |address: &str| address.trim_end_matches('/').to_owned();
    address.len() <= LONGEST_ADDRESS
        && !address.contains(['%', '?', '#'])
        && Url::parse(address).is_ok_and(|asked| plain(asked.as_str()) == plain(address))
}

fn check_site(key: &str, url: &str) -> Result<(), String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    let host = rest.map_or("", |rest| rest.split('/').next().unwrap_or(rest));
    let refused = || {
        format!(
            "`{key}` must be a site's address as its server is asked for it, up to {LONGEST_ADDRESS} characters with no `%`, `.` or `..` part, not {url:?}"
        )
    };
    check_host(host).map_err(|_| refused())?;
    let name = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    let is_under = |site: &str| {
        name.strip_suffix(site)
            .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
    };
    if GITHUB_HOSTS.into_iter().any(is_under) {
        return Err(format!(
            "`{key}` is an address of GitHub's, where a file under a project's name can be anybody's: name the repository in `origin.github`, which takes its releases"
        ));
    }
    if is_asked_as_written(url) {
        Ok(())
    } else {
        Err(refused())
    }
}

/// A path under a vendor's site: plain parts, with nothing that would
/// change the address asked.
fn check_site_path(path: &str, of_a_release: &str) -> Result<(), String> {
    check_relative(path)?;
    if path.ends_with('/') || !is_asked_as_written(&format!("https://site/{of_a_release}")) {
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

fn check_packages(origin: &Origin) -> Result<(), String> {
    if origin.package.is_some() {
        return Err("name either `package` or `packages`".into());
    }
    if origin.tag.is_some() {
        return Err("each has a version of its own, so `origin.tag` is for `package` alone".into());
    }
    for (i, package) in origin.packages.iter().enumerate() {
        check_apt_word(package)?;
        if origin.packages[..i].contains(package) {
            return Err(format!("{package} is named twice"));
        }
    }
    Ok(())
}

fn check_host(host: &str) -> Result<(), String> {
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    let label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let port_ok =
        port.is_none_or(|port| port.chars().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|n| n != 0));
    if name.split('.').all(label) && port_ok {
        Ok(())
    } else {
        Err(format!(
            "{host:?} is not a host's name, such as `downloads.example.org`"
        ))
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
