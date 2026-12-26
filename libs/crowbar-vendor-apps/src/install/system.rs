use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::Context;
use crate::digest::{Expected, Hashes};
use crate::origin::{Asset, Release};
use crate::output::Output;
use crate::store::Record;
use crate::{beneath, checksum, fetch, format, origin};
use crowbar_actions::error::ActionError;
use crowbar_actions::root_helper;
use crowbar_actions::vendor_apps::recipe::{Found, Recipe, System};
use crowbar_actions::vendor_apps::{VendorAppSystem, VendorAppSystemProgram};
use crowbar_ipc::root_helper::{
    RootAct, SystemFile, SystemFilesInstalled, SystemFilesOf, SystemFilesRequest, SystemFilesRule, list_text,
};
use sha2::{Digest, Sha256};

const PACKAGE: &str = "package";
const LISTED: &str = "the SHA-256 CrowbarOS lists for the package";
const FILES_ARE_GONE: &str =
    "Root has none of its files in place, as after a snapshot is restored. Install it again, or remove it.";

fn rule(cx: &Context, name: &str) -> Result<SystemFilesRule, ActionError> {
    let unusable = |why: String| ActionError::corrupt_state(format!("CrowbarOS's list of files for {name} {why}."));
    SystemFilesRule::read(&cx.places.system_files(), name)
        .map_err(|e| unusable(format!("cannot be used: {e}")))?
        .ok_or_else(|| unusable("is not here, so root puts none in place".into()))
}

pub(super) fn release(cx: &Context, found: &Found, machine: &str) -> Result<Release, String> {
    let recipe = found.download()?;
    if recipe.system.is_none() {
        return origin::release(recipe, machine);
    }
    let listed = rule(cx, &found.name).map_err(|e| e.message)?.release;
    let repository = recipe.origin.apt.as_deref().unwrap_or_default().trim_end_matches('/');
    let architecture = recipe.asset(machine)?;
    let packages = recipe.origin.every_package();
    let asset = |(number, package): (usize, &&str)| {
        let file = listed
            .packages
            .get(*package)
            .ok_or_else(|| format!("CrowbarOS's list of files for {} has no package {package}", found.name))?;
        Ok(Asset {
            name: file.path.rsplit('/').next().unwrap_or(&file.path).to_string(),
            key: (number == 0).then(|| architecture.to_string()),
            url: format!("{repository}/{}", file.path),
            digest: Some(format!("sha256:{}", file.sha256)),
            size: Some(file.bytes),
        })
    };
    Ok(Release {
        origin: format!("{repository}, as CrowbarOS lists it, {}", packages.join(" and ")),
        assets: packages.iter().enumerate().map(asset).collect::<Result<_, String>>()?,
        tag: listed.version,
        redirects: recipe.origin.redirects.clone(),
    })
}

pub(super) fn expected(recipe: &Recipe, release: &Release, asset: &Asset, machine: &str) -> Result<Expected, String> {
    let mut expected = checksum::expected(&recipe.checksum, release, asset, machine)?;
    if recipe.system.is_some() {
        expected.source = LISTED.into();
    }
    Ok(expected)
}

pub(super) fn download_size(recipe: &Recipe, release: &Release, asset: &Asset) -> Option<u64> {
    match recipe.system {
        Some(_) => release.assets.iter().map(|asset| asset.size).sum(),
        None => asset.size,
    }
}

pub(super) fn more_packages(
    recipe: &Recipe,
    release: &Release,
    asset: &str,
    machine: &str,
) -> Result<Vec<(String, Expected)>, String> {
    let others = release.assets.iter().filter(|other| other.name != asset);
    others
        .filter(|_| recipe.system.is_some())
        .map(|other| Ok((other.name.clone(), expected(recipe, release, other, machine)?)))
        .collect()
}

pub(super) struct Unpacked {
    folder: Cleared,
    pub(super) hashes: Hashes,
    pub(super) goes_in: String,
    request: SystemFilesRequest,
}

struct Cleared(PathBuf);

impl Drop for Cleared {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn split(path: &str) -> (&Path, &OsStr) {
    let path = Path::new(path);
    (
        path.parent().unwrap_or(Path::new("")),
        path.file_name().unwrap_or_default(),
    )
}

fn arrange(system: &System, package: &Path, files: &Path) -> Result<(), String> {
    let missing = |path: &str| format!("the packages hold no {path}");
    let dir = |root: &Path, folder: &Path| beneath::dir(root, folder, false);
    let take = |path: &str, to: &Path| {
        let (folder, name) = split(path);
        let from = dir(package, folder)?.ok_or_else(|| missing(path))?;
        from.kind(name).ok_or_else(|| missing(path))?;
        std::fs::rename(from.through(name), to).map_err(|e| format!("cannot move {path}: {e}"))
    };
    take(&system.from, files)?;
    for path in &system.leave {
        let (folder, name) = split(path);
        if let Some(dir) = dir(files, folder)? {
            dir.remove_all(name)?;
        }
    }
    for (path, from) in &system.also {
        let (folder, name) = split(path);
        let into = beneath::ensure_dir(files, folder)?;
        if into.kind(name).is_some() {
            return Err(format!("the packages hold {path} twice"));
        }
        take(from, &into.through(name))?;
    }
    Ok(())
}

fn whole_path_of(files: &Path) -> Result<String, String> {
    let path = files
        .canonicalize()
        .map_err(|e| format!("cannot find {}: {e}", files.display()))?;
    Ok(path.display().to_string())
}

fn listed(files: &Path) -> Result<Vec<SystemFile>, String> {
    use std::os::unix::fs::PermissionsExt;
    let cannot = |e: std::io::Error| format!("cannot read what was unpacked: {e}");
    let mut found = Vec::new();
    let mut folders = vec![files.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).map_err(cannot)? {
            let entry = entry.map_err(cannot)?;
            let meta = entry.metadata().map_err(cannot)?;
            let path = entry.path();
            if meta.is_dir() {
                folders.push(path);
                continue;
            }
            let inside = path.strip_prefix(files).unwrap_or(&path).display().to_string();
            if !meta.is_file() {
                return Err(format!(
                    "{inside} is no plain file, and root puts nothing else in place"
                ));
            }
            let is_program = meta.permissions().mode() & 0o111 != 0;
            found.push(SystemFile::of_root(inside, is_program, fetch::hashes_of(&path)?.sha256));
        }
    }
    Ok(found)
}

impl Unpacked {
    pub(super) fn of(
        cx: &Context,
        found: &Found,
        packages: &[&Path],
        hashes: Hashes,
        out: &Output<'_>,
    ) -> Result<Option<Self>, ActionError> {
        let recipe = found.download().map_err(ActionError::invalid_input)?;
        let Some(system) = &recipe.system else {
            return Ok(None);
        };
        let rule = rule(cx, &found.name)?;
        out.out_line("The downloads match their SHA-256. Unpacking them.");
        let folder = Cleared(cx.home.unpacked(&found.name));
        let ready = || {
            let (package, files) = (folder.0.join(PACKAGE), folder.0.join("files"));
            for download in packages {
                format::unpack(recipe.format, download, "", &package)?;
            }
            arrange(system, &package, &files)?;
            let listed = rule.arranged(listed(&files)?);
            let differs = |why: String| format!("the packages hold other files than CrowbarOS lists: {why}");
            rule.check_list(&listed).map_err(differs)?;
            if fetch::hex(&Sha256::digest(list_text(&listed))) != rule.release.list_sha256 {
                return Err(differs("the list's SHA-256 is another".into()));
            }
            Ok(SystemFilesRequest {
                name: found.name.clone(),
                version: rule.release.version.clone(),
                from: whole_path_of(&files)?,
                files: listed,
            })
        };
        let request = ready().map_err(ActionError::io)?;
        Ok(Some(Self {
            folder,
            hashes,
            goes_in: rule.folder,
            request,
        }))
    }

    pub(super) fn act(&self) -> RootAct {
        RootAct::system_files_install(&self.request)
    }

    pub(super) fn files(&self) -> &Path {
        Path::new(&self.request.from)
    }

    pub(super) fn package(&self) -> PathBuf {
        self.folder.0.join(PACKAGE)
    }

    pub(super) fn link_into(&self, app: &Path, links: &BTreeMap<String, String>) -> Result<(), String> {
        std::fs::create_dir_all(app).map_err(|e| format!("cannot make {}: {e}", app.display()))?;
        for target in links.values() {
            let (folder, name) = split(target);
            beneath::ensure_dir(app, folder)?.create_symlink(name, &Path::new(&self.goes_in).join(target))?;
        }
        Ok(())
    }
}

pub(super) fn refuse_to_replace(record: Option<&Record>) -> Result<(), ActionError> {
    match record.and_then(|record| record.system.as_ref()) {
        Some(folder) => Err(ActionError::conflict(format!(
            "The one installed has its files in {folder}, and this recipe would leave them there. Remove it first."
        ))),
        None => Ok(()),
    }
}

pub(super) fn in_place(socket: &Path, name: &str) -> Result<Option<SystemFilesOf>, ActionError> {
    let answer = root_helper::run_query(socket, RootAct::system_files_installed(name)).map_err(|e| {
        ActionError::new(
            e.kind,
            format!("Which files root has in place for {name} is not known: {}", e.message),
        )
    })?;
    let installed: SystemFilesInstalled = serde_json::from_value(answer)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable answer from the root helper: {e}")))?;
    Ok(installed.app)
}

pub(super) fn of_the_app(
    cx: &Context,
    socket: &Path,
    name: &str,
    record: &Record,
) -> Result<Option<SystemFilesOf>, ActionError> {
    let has_none =
        record.system.is_none() && matches!(SystemFilesRule::read(&cx.places.system_files(), name), Ok(None));
    if has_none { Ok(None) } else { in_place(socket, name) }
}

pub(super) fn release_in_place(socket: &Path, name: &str) -> Result<Option<SystemFilesOf>, ActionError> {
    let there = in_place(socket, name)?;
    Ok(there.filter(|app| app.in_place.is_some()))
}

pub(super) fn files_are_gone() -> ActionError {
    ActionError::conflict(FILES_ARE_GONE)
}

pub(super) fn is_up_to_date(cx: &Context, name: &str, there: Option<&SystemFilesOf>) -> Result<bool, ActionError> {
    let Some(there) = there.filter(|app| !app.changing).and_then(|app| app.in_place.as_ref()) else {
        return Ok(false);
    };
    Ok(there.list_sha256 == rule(cx, name)?.release.list_sha256)
}

pub(super) fn details(cx: &Context, socket: &Path, name: &str, record: Option<&Record>) -> VendorAppSystem {
    let rule = rule(cx, name);
    let there = in_place(socket, name);
    let error = there.as_ref().err().or(rule.as_ref().err()).map(|e| e.message.clone());
    let there = there.ok().flatten();
    let changing = there.as_ref().is_some_and(|app| app.changing);
    let recorded = record.and_then(|record| record.system.clone());
    let kept_in = there.as_ref().map(|app| app.folder.clone()).or(recorded);
    let version = there.and_then(|app| app.in_place).map(|there| there.version);
    let Ok(rule) = rule else {
        return VendorAppSystem {
            folder: kept_in,
            release: None,
            files: None,
            programs: Vec::new(),
            groups: Vec::new(),
            in_place: version,
            changing,
            error,
        };
    };
    VendorAppSystem {
        groups: rule.groups().into_iter().map(String::from).collect(),
        folder: Some(kept_in.unwrap_or(rule.folder)),
        release: Some(rule.release.version),
        files: Some(rule.release.files),
        programs: (rule.special.into_iter())
            .map(|(path, program)| VendorAppSystemProgram {
                path,
                mode: program.mode.as_str().to_string(),
                group: program.group,
            })
            .collect(),
        in_place: version,
        changing,
        error,
    }
}
